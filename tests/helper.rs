//! Run wadi-helper on a private message bus with a stand-in for logind.
//! The buses of the person running this are never touched.
use dbus::{
    Message,
    channel::{Channel, default_reply},
    message::MessageType,
};
use std::{
    fs::File,
    io::{BufRead, BufReader, ErrorKind, Read, Write},
    os::{fd::OwnedFd, unix::net::UnixStream},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

const SOON: Duration = Duration::from_secs(5);
const QUIET: Duration = Duration::from_millis(200);

struct Daemon(Child, String);
impl Daemon {
    fn new() -> Self {
        let mut child = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--nopidfile", "--print-address"])
            .args(["--address=unix:tmpdir=/tmp"])
            .stdout(Stdio::piped())
            .spawn()
            .expect("dbus-daemon");
        let mut address = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut address)
            .unwrap();
        Self(child, address.trim().into())
    }
    fn connect(&self) -> Channel {
        let mut bus = Channel::open_private(&self.1).unwrap();
        bus.register().unwrap();
        bus
    }
}
impl Drop for Daemon {
    fn drop(&mut self) {
        self.0.kill().unwrap();
        self.0.wait().unwrap();
    }
}

fn own(bus: &Channel, name: &str) {
    let ask = Message::call_with_args(
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "RequestName",
        (name, 4u32),
    );
    let reply = bus.send_with_reply_and_block(ask, SOON).unwrap();
    assert_eq!(reply.read1::<u32>().unwrap(), 1);
}

/// Hands out inhibitors like logind and can tell when they are closed.
struct Login(Channel, std::cell::RefCell<String>);
impl Login {
    fn new(daemon: &Daemon) -> Self {
        let bus = daemon.connect();
        own(&bus, "org.freedesktop.login1");
        Self(bus, Default::default())
    }
    fn grant(&self) -> File {
        self.reply(true).unwrap()
    }
    fn refuse(&self) {
        assert!(self.reply(false).is_none());
    }
    fn reply(&self, grant: bool) -> Option<File> {
        let start = Instant::now();
        loop {
            assert!(start.elapsed() < SOON, "nobody asked for an inhibitor");
            let Some(message) = self.0.blocking_pop_message(QUIET).unwrap() else {
                continue;
            };
            if message.msg_type() != MessageType::MethodCall {
                continue;
            }
            assert_eq!(message.member().as_deref(), Some("Inhibit"));
            let (what, _, _, mode) = message.read4::<&str, &str, &str, &str>().unwrap();
            assert_eq!((what, mode), ("sleep", "delay"));
            *self.1.borrow_mut() = message.sender().unwrap().to_string();
            if !grant {
                self.0.send(default_reply(&message).unwrap()).unwrap();
                self.0.flush();
                return None;
            }
            let (read, write) = rustix::pipe::pipe().unwrap();
            self.0.send(message.method_return().append1(write)).unwrap();
            self.0.flush();
            return Some(File::from(read));
        }
    }
    fn sleep(&self, start: bool) {
        let signal = Message::new_signal(
            "/org/freedesktop/login1",
            "org.freedesktop.login1.Manager",
            "PrepareForSleep",
        );
        self.0.send(signal.unwrap().append1(start)).unwrap();
        self.0.flush();
    }
}

fn released(hold: &File) -> bool {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    let mut fds = [PollFd::new(hold, PollFlags::IN)];
    let wait = Timespec {
        tv_sec: 0,
        tv_nsec: QUIET.subsec_nanos().into(),
    };
    poll(&mut fds, Some(&wait)).unwrap();
    fds[0].revents().contains(PollFlags::HUP)
}

/// A signal that only `to` gets, whatever it listens to.
fn forge<A: dbus::arg::AppendAll>(bus: &Channel, to: &str, signal: [&str; 3], args: A) {
    let mut message = Message::new_signal(signal[0], signal[1], signal[2]).unwrap();
    message.append_all(args);
    message.set_destination(Some(to.into()));
    bus.send(message).unwrap();
    bus.flush();
}

struct Helper(Child, UnixStream);
impl Helper {
    fn new(system: &str, session: &str) -> Self {
        let (ours, theirs) = UnixStream::pair().unwrap();
        ours.set_read_timeout(Some(SOON)).unwrap();
        let child = Command::new(env!("CARGO_BIN_EXE_wadi-helper"))
            .env("DBUS_SYSTEM_BUS_ADDRESS", system)
            .env("DBUS_SESSION_BUS_ADDRESS", session)
            .stdin(OwnedFd::from(theirs))
            .spawn()
            .unwrap();
        Self(child, ours)
    }
    fn hears(&mut self, expected: u8) {
        let mut byte = [0];
        self.1.read_exact(&mut byte).unwrap();
        assert_eq!(byte[0] as char, expected as char);
    }
    fn silent(&mut self) {
        self.1.set_read_timeout(Some(QUIET)).unwrap();
        let result = self.1.read(&mut [0]);
        assert_eq!(result.unwrap_err().kind(), ErrorKind::WouldBlock);
        self.1.set_read_timeout(Some(SOON)).unwrap();
    }
    fn go(&mut self) {
        self.1.write_all(b"G").unwrap();
    }
    fn exit(&mut self) -> Option<i32> {
        let start = Instant::now();
        while start.elapsed() < SOON {
            if let Some(status) = self.0.try_wait().unwrap() {
                return status.code();
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("still running");
    }
}
impl Drop for Helper {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn saver<A: dbus::arg::AppendAll>(path: &str, method: &str, args: A) -> Message {
    let name = "org.freedesktop.ScreenSaver";
    Message::call_with_args(name, path, name, method, args)
}

fn stay(bus: &Channel, path: &str) -> u32 {
    let ask = saver(path, "Inhibit", ("test", "a video"));
    let cookie = bus.send_with_reply_and_block(ask, SOON).unwrap();
    cookie.read1().unwrap()
}

fn ticks(child: &Child) -> u64 {
    let stat = std::fs::read_to_string(format!("/proc/{}/stat", child.id())).unwrap();
    let fields: Vec<_> = stat.split(' ').collect();
    fields[13].parse::<u64>().unwrap() + fields[14].parse::<u64>().unwrap()
}

/// How often each thread went to sleep, the ones waiting on a bus included.
fn switches(child: &Child) -> Vec<String> {
    let tasks = std::fs::read_dir(format!("/proc/{}/task", child.id())).unwrap();
    let mut all: Vec<_> = tasks
        .map(|task| {
            let status = std::fs::read_to_string(task.unwrap().path().join("status")).unwrap();
            let keep = |l: &&str| l.starts_with("Pid:") || l.starts_with("voluntary_ctxt");
            status.lines().filter(keep).collect()
        })
        .collect();
    all.sort();
    assert_eq!(all.len(), 3, "one thread for each bus");
    all
}

#[test]
fn sleep_waits_for_the_answer_every_time() {
    let (system, session) = (Daemon::new(), Daemon::new());
    let login = Login::new(&system);
    let mut helper = Helper::new(&system.1, &session.1);
    let mut hold = login.grant();
    helper.silent();
    for _ in 0..2 {
        login.sleep(true);
        helper.hears(b'S');
        assert!(!released(&hold), "let go before the lock");
        helper.go();
        assert!(released(&hold));
        login.sleep(false);
        hold = login.grant();
        helper.hears(b'W');
        assert!(!released(&hold));
    }
    // A sleep that was called off keeps the first inhibitor.
    login.sleep(true);
    helper.hears(b'S');
    login.sleep(false);
    helper.hears(b'W');
    // The answer to it comes too late and must not count.
    helper.go();
    assert!(!released(&hold));
    // The compositor is gone, and with it everything this held.
    helper.1.shutdown(std::net::Shutdown::Both).unwrap();
    assert_eq!(helper.exit(), Some(0));
    assert!(released(&hold));
}

#[test]
fn nobody_else_can_announce_sleep_or_end_a_request() {
    let (system, session) = (Daemon::new(), Daemon::new());
    let login = Login::new(&system);
    let mut helper = Helper::new(&system.1, &session.1);
    let hold = login.grant();
    let stranger = system.connect();
    let name = login.1.borrow().clone();
    let sleep = [
        "/org/freedesktop/login1",
        "org.freedesktop.login1.Manager",
        "PrepareForSleep",
    ];
    forge(&stranger, &name, sleep, (true,));
    forge(&stranger, &name, sleep, ("not a boolean",));
    helper.silent();
    assert!(!released(&hold));
    // Nor call off a real one.
    login.sleep(true);
    helper.hears(b'S');
    forge(&stranger, &name, sleep, (false,));
    helper.silent();
    helper.go();
    assert!(released(&hold));

    let (video, stranger) = (session.connect(), session.connect());
    let ask = saver("/ScreenSaver", "Inhibit", ("test", "a video"));
    let reply = video.send_with_reply_and_block(ask, SOON).unwrap();
    helper.hears(b'I');
    let name = reply.sender().unwrap().to_string();
    let left = [
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "NameOwnerChanged",
    ];
    let gone = video.unique_name().unwrap().to_string();
    forge(&stranger, &name, left, (gone.clone(), gone, ""));
    forge(&stranger, &name, left, (1u32,));
    helper.silent();
    drop(video);
    helper.hears(b'R');
}

#[test]
fn a_refusal_at_the_start_is_not_forever() {
    let (system, session) = (Daemon::new(), Daemon::new());
    let login = Login::new(&system);
    let mut helper = Helper::new(&system.1, &session.1);
    // Logind refuses while a sleep is under way.
    login.refuse();
    helper.silent();
    login.sleep(false);
    let hold = login.grant();
    helper.hears(b'W');
    login.sleep(true);
    helper.hears(b'S');
    assert!(!released(&hold));
    helper.go();
    assert!(released(&hold));
}

#[test]
fn programs_keep_the_screen_on_until_the_last_lets_go() {
    let (system, session) = (Daemon::new(), Daemon::new());
    let login = Login::new(&system);
    let mut helper = Helper::new(&system.1, &session.1);
    let _hold = login.grant();
    helper.silent();
    let (first, second) = (session.connect(), session.connect());
    let a = stay(&first, "/org/freedesktop/ScreenSaver");
    helper.hears(b'I');
    let b = stay(&first, "/ScreenSaver");
    let c = stay(&second, "/ScreenSaver");
    assert!(a != 0 && a != b && b != c && a != c);
    let drop = |bus: &Channel, cookie: u32| {
        bus.send_with_reply_and_block(saver("/ScreenSaver", "UnInhibit", (cookie,)), SOON)
    };
    // Nobody ends the request of another program, or one twice.
    assert!(drop(&second, a).is_err());
    drop(&first, a).unwrap();
    assert!(drop(&first, a).is_err());
    drop(&second, c).unwrap();
    helper.silent();
    // This program leaves without a word.
    std::mem::drop(first);
    helper.hears(b'R');

    for wrong in [
        saver("/ScreenSaver", "Inhibit", (1u32,)),
        saver("/ScreenSaver", "UnInhibit", ("x",)),
        saver("/elsewhere", "Inhibit", ("a", "b")),
        saver("/ScreenSaver", "Nothing", ()),
    ] {
        assert!(second.send_with_reply_and_block(wrong, SOON).is_err());
    }
    let many: Vec<_> = (0..256).map(|_| stay(&second, "/ScreenSaver")).collect();
    helper.hears(b'I');
    let over = saver("/ScreenSaver", "Inhibit", ("a", "b"));
    assert!(second.send_with_reply_and_block(over, SOON).is_err());
    for cookie in many {
        drop(&second, cookie).unwrap();
    }
    helper.hears(b'R');

    // Others come and go on both buses without waking this program, even
    // while it watches the one that asked.
    stay(&second, "/ScreenSaver");
    helper.hears(b'I');
    std::thread::sleep(QUIET);
    let before = (ticks(&helper.0), switches(&helper.0));
    for _ in 0..20 {
        session.connect();
        system.connect();
    }
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!((ticks(&helper.0), switches(&helper.0)), before);
}

#[test]
fn takes_over_when_another_desktop_leaves() {
    let (system, session) = (Daemon::new(), Daemon::new());
    let login = Login::new(&system);
    let other = session.connect();
    own(&other, "org.freedesktop.ScreenSaver");
    let mut helper = Helper::new(&system.1, &session.1);
    let _hold = login.grant();
    let program = session.connect();
    // The other desktop still gets the requests.
    let ask = saver("/ScreenSaver", "Inhibit", ("test", "a video"));
    program.send(ask).unwrap();
    program.flush();
    let start = Instant::now();
    let heard = loop {
        assert!(start.elapsed() < SOON, "the other desktop lost its name");
        match other.blocking_pop_message(QUIET).unwrap() {
            Some(m) if m.msg_type() == MessageType::MethodCall => break m,
            _ => {}
        }
    };
    assert_eq!(heard.member().as_deref(), Some("Inhibit"));
    helper.silent();
    drop(other);
    // The bus passes the name on in the same step that ends the connection.
    let start = Instant::now();
    while program
        .send_with_reply_and_block(saver("/ScreenSaver", "UnInhibit", (0u32,)), SOON)
        .unwrap_err()
        .message()
        != Some("unknown cookie")
    {
        assert!(start.elapsed() < SOON, "nobody took over");
        std::thread::sleep(Duration::from_millis(10));
    }
    helper.silent();
    stay(&program, "/ScreenSaver");
    helper.hears(b'I');
    drop(program);
    helper.hears(b'R');
}

#[test]
fn a_missing_or_lost_bus_is_not_the_end_of_the_other() {
    let nowhere = "unix:path=/nonexistent/wadi";
    assert_eq!(Helper::new(nowhere, nowhere).exit(), Some(0));

    // Without logind, programs can still keep the screen on.
    let session = Daemon::new();
    let mut helper = Helper::new(nowhere, &session.1);
    helper.silent();
    let bus = session.connect();
    stay(&bus, "/ScreenSaver");
    helper.hears(b'I');
    // The name is taken, so a second one waits for the first to end.
    let mut second = Helper::new(nowhere, &session.1);
    second.silent();
    drop(helper);
    second.silent();
    stay(&bus, "/ScreenSaver");
    second.hears(b'I');

    // Without a session bus, sleep still waits. A refusal is not a crash.
    let system = Daemon::new();
    let login = Login::new(&system);
    let mut helper = Helper::new(&system.1, nowhere);
    let hold = login.grant();
    login.sleep(true);
    helper.hears(b'S');
    helper.go();
    assert!(released(&hold));
    login.sleep(false);
    while let Some(message) = login.0.blocking_pop_message(QUIET).unwrap() {
        if message.msg_type() == MessageType::MethodCall {
            login.0.send(default_reply(&message).unwrap()).unwrap();
            login.0.flush();
        }
    }
    helper.hears(b'W');
    // A bus that dies later is an error, so the compositor starts it anew.
    drop(login);
    drop(system);
    assert_eq!(helper.exit(), Some(1));
}

#[test]
fn refuses_to_run_by_hand() {
    let mut command = Command::new(env!("CARGO_BIN_EXE_wadi-helper"));
    let status = command.arg("--help").stdin(Stdio::null()).status().unwrap();
    assert_eq!(status.code(), Some(2));
}
