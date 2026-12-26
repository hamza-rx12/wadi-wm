//! X11 apps through xwayland-satellite, a separate program that shows their
//! windows as Wayland windows. Wadi only holds the address of the X11 display.
//! The first app that connects to it starts the program.
use super::Host;
use rustix::{
    io::FdFlags,
    net::{AddressFamily, SocketAddrUnix, SocketFlags, SocketType},
};
use smithay::reexports::calloop::{
    Interest, LoopHandle, Mode, PostAction, RegistrationToken, generic::Generic,
};
use std::{
    fs::{self, OpenOptions, Permissions},
    io::{self, Write},
    os::{
        fd::{AsRawFd, OwnedFd},
        unix::{
            fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
            net::UnixListener,
        },
    },
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

const PROGRAM: &str = "xwayland-satellite";
const DISPLAYS: u32 = 64;
const FAILURES: usize = 3;
const WINDOW: Duration = Duration::from_secs(60);

/// A claimed display number. Dropping it removes both files.
struct Display {
    number: u32,
    socket: Option<UnixListener>,
    paths: Vec<PathBuf>,
    /// X11 libraries try this name first, and anyone on the computer could
    /// take it to pose as the display. Nothing listens here, so they go on to
    /// the file, which only this user can open.
    _name: OwnedFd,
}

impl Display {
    fn claim(tmp: &Path) -> io::Result<Self> {
        let sockets = tmp.join(".X11-unix");
        check_folder(&sockets)?;
        let mut last = io::Error::other("every display number is in use");
        for number in 0..DISPLAYS {
            match Self::take(tmp, &sockets, number) {
                Ok(display) => return Ok(display),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) if error.kind() == io::ErrorKind::AddrInUse => {}
                Err(error) => last = error,
            }
        }
        Err(last)
    }

    fn take(tmp: &Path, sockets: &Path, number: u32) -> io::Result<Self> {
        let path = sockets.join(format!("X{number}"));
        let new = || {
            rustix::net::socket_with(
                AddressFamily::UNIX,
                SocketType::STREAM,
                SocketFlags::CLOEXEC | SocketFlags::NONBLOCK,
                None,
            )
        };
        let name = new()?;
        let hidden = SocketAddrUnix::new_abstract_name(path.as_os_str().as_encoded_bytes())?;
        // Only one server can have the name, so no two take over an old lock.
        rustix::net::bind(&name, &hidden)?;
        let lock = tmp.join(format!(".X{number}-lock"));
        if !take_lock(&lock)? {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        // From here on an error removes what was made so far.
        let mut paths = Paths(vec![lock]);
        // The lock is ours, so a file here belongs to a server that is gone.
        match fs::remove_file(&path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        let socket = new()?;
        rustix::net::bind(&socket, &SocketAddrUnix::new(&path)?)?;
        paths.0.push(path.clone());
        // Nobody can connect before listen().
        fs::set_permissions(&path, Permissions::from_mode(0o600))?;
        rustix::net::listen(&socket, 128)?;
        Ok(Self {
            number,
            socket: Some(socket.into()),
            paths: std::mem::take(&mut paths.0),
            _name: name,
        })
    }
}

impl Drop for Display {
    fn drop(&mut self) {
        // The lock goes last, so nobody claims a number that is half free.
        self.socket = None;
        for path in self.paths.iter().rev() {
            let _ = fs::remove_file(path);
        }
    }
}

struct Paths(Vec<PathBuf>);
impl Drop for Paths {
    fn drop(&mut self) {
        for path in self.0.iter().rev() {
            let _ = fs::remove_file(path);
        }
    }
}

/// Everyone shares this folder. Its owner could replace the sockets in it, and
/// without the sticky bit so could anyone else.
fn check_folder(path: &Path) -> io::Result<()> {
    match fs::DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => return fs::set_permissions(path, Permissions::from_mode(0o1777)),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    let info = fs::symlink_metadata(path)?;
    let owner = info.uid() == 0 || info.uid() == rustix::process::geteuid().as_raw();
    let shared = info.mode() & 0o002 != 0;
    if !info.is_dir() || !owner || (shared && info.mode() & 0o1000 == 0) {
        return Err(io::Error::other(format!("{} is not safe", path.display())));
    }
    Ok(())
}

/// The file format that every X server uses. False if a running one has it.
fn take_lock(path: &Path) -> io::Result<bool> {
    for _ in 0..2 {
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o444)
            .open(path);
        match file {
            Ok(mut file) => {
                if let Err(error) = writeln!(file, "{:>10}", std::process::id()) {
                    let _ = fs::remove_file(path);
                    return Err(error);
                }
                return Ok(true);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
        if !abandoned(path) || fs::remove_file(path).is_err() {
            return Ok(false);
        }
    }
    Ok(false)
}

/// Whether the server that wrote this lock is gone. In doubt it is not.
fn abandoned(path: &Path) -> bool {
    use rustix::{io::Errno, process};
    if !fs::symlink_metadata(path).is_ok_and(|info| info.is_file() && info.len() == 11) {
        return false;
    }
    fs::read_to_string(path)
        .ok()
        .and_then(|text| text.trim().parse().ok())
        .filter(|pid| *pid > 0)
        .and_then(process::Pid::from_raw)
        .is_some_and(|pid| process::test_kill_process(pid) == Err(Errno::SRCH))
}

pub(super) struct X11 {
    sources: LoopHandle<'static, Host>,
    display: Option<Display>,
    /// Waits for the first app.
    watch: Option<RegistrationToken>,
    program: Option<Child>,
    failures: Vec<Instant>,
}

impl X11 {
    pub fn new(sources: LoopHandle<'static, Host>) -> Self {
        Self {
            sources,
            display: None,
            watch: None,
            program: None,
            failures: Vec::new(),
        }
    }

    /// DISPLAY for programs that Wadi starts.
    pub fn name(&self) -> Option<String> {
        let display = self.display.as_ref()?;
        Some(format!(":{}", display.number))
    }

    fn wait(&mut self) -> io::Result<()> {
        let Some(socket) = self.display.as_ref().and_then(|d| d.socket.as_ref()) else {
            return Ok(());
        };
        // An app that waited for a program that died would start the next one.
        while socket.accept().is_ok() {}
        let events = Generic::new(socket.try_clone()?, Interest::READ, Mode::Level);
        let watch = self.sources.insert_source(events, |_, _, host| {
            host.x11.watch = None;
            host.start_x11();
            Ok(PostAction::Remove)
        });
        self.watch = Some(watch.map_err(|e| io::Error::other(e.to_string()))?);
        Ok(())
    }

    fn stop(&mut self) {
        if let Some(watch) = self.watch.take() {
            self.sources.remove(watch);
        }
        if let Some(mut program) = self.program.take() {
            let _ = program.kill();
            let _ = program.wait();
        }
        self.display = None;
    }
}

impl Drop for X11 {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Host {
    /// Runs before any program starts, so that all of them get DISPLAY.
    pub(super) fn apply_x11(&mut self) {
        let Some(wanted) = self.engine.x11.take() else {
            return;
        };
        // A reload is also the way back after too many failures.
        self.x11.failures.clear();
        if !wanted {
            self.x11.stop();
            return;
        }
        if self.x11.display.is_some() {
            return;
        }
        if !super::away::installed(PROGRAM) {
            diagnostic!("wadi-nested: {PROGRAM} is not installed, so X11 apps cannot open");
            return;
        }
        let result = Display::claim(Path::new("/tmp")).and_then(|display| {
            self.x11.display = Some(display);
            self.x11.wait()
        });
        if let Err(error) = result {
            self.x11.stop();
            diagnostic!("wadi-nested: X11 apps cannot open: {error}");
        }
    }

    fn start_x11(&mut self) {
        let Some(display) = &self.x11.display else {
            return;
        };
        let Some(socket) = &display.socket else {
            return;
        };
        // Only this descriptor may reach the program. Nothing else starts
        // programs meanwhile, since only this thread does.
        close_fds::set_fds_cloexec_threadsafe(3, &[]);
        let cursor = self.cursor.size().to_string();
        let result = rustix::io::fcntl_setfd(socket, FdFlags::empty())
            .map_err(io::Error::from)
            .and_then(|()| {
                Command::new(PROGRAM)
                    .arg(format!(":{}", display.number))
                    .arg("-listenfd")
                    .arg(socket.as_raw_fd().to_string())
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .env("WAYLAND_DISPLAY", &self.display)
                    .env("RUST_LOG", "warn")
                    .env("XCURSOR_SIZE", &cursor)
                    .env_remove("WAYLAND_SOCKET")
                    .env_remove("DISPLAY")
                    .spawn()
            });
        let _ = rustix::io::fcntl_setfd(socket, FdFlags::CLOEXEC);
        match result {
            Ok(program) => self.x11.program = Some(program),
            Err(error) => {
                self.x11.stop();
                diagnostic!("wadi-nested: cannot start {PROGRAM}: {error}");
            }
        }
    }

    /// Call after SIGCHLD.
    pub(super) fn reap_x11(&mut self) {
        let Some(program) = &mut self.x11.program else {
            return;
        };
        let Ok(Some(status)) = program.try_wait() else {
            return;
        };
        self.x11.program = None;
        if self.stop {
            return;
        }
        let now = Instant::now();
        let failures = &mut self.x11.failures;
        failures.retain(|at| now.duration_since(*at) < WINDOW);
        failures.push(now);
        if failures.len() >= FAILURES {
            self.x11.stop();
            diagnostic!(
                "wadi-nested: {PROGRAM} keeps ending ({status}), so X11 apps cannot open until the next reload"
            );
            return;
        }
        diagnostic!("wadi-nested: {PROGRAM} ended with {status}, the next X11 app starts it again");
        if let Err(error) = self.x11.wait() {
            self.x11.stop();
            diagnostic!("wadi-nested: X11 apps cannot open: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixStream;

    fn files(tmp: &Path) -> usize {
        let count = |dir: &Path| fs::read_dir(dir).unwrap().count();
        count(tmp) - 1 + count(&tmp.join(".X11-unix"))
    }

    #[test]
    fn a_display_belongs_to_one_server_and_leaves_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let first = Display::claim(tmp.path()).unwrap();
        let second = Display::claim(tmp.path()).unwrap();
        assert_eq!((first.number, second.number), (0, 1));
        assert_eq!(files(tmp.path()), 4);
        let path = tmp.path().join(".X11-unix/X0");
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
        UnixStream::connect(&path).unwrap();
        // The other name refuses, and libraries then use the file.
        use std::os::{linux::net::SocketAddrExt, unix::net::SocketAddr};
        let name = SocketAddr::from_abstract_name(path.as_os_str().as_encoded_bytes()).unwrap();
        let error = UnixStream::connect_addr(&name).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::ConnectionRefused);
        let lock = fs::read_to_string(tmp.path().join(".X0-lock")).unwrap();
        assert_eq!(lock, format!("{:>10}\n", std::process::id()));
        drop(first);
        // Another test may be starting a program, which holds a copy of every
        // descriptor until it runs. Wadi itself waits for that.
        let limit = Instant::now() + Duration::from_secs(10);
        while Display::claim(tmp.path()).unwrap().number != 0 {
            assert!(Instant::now() < limit);
            std::thread::sleep(Duration::from_millis(1));
        }
        drop(second);
        assert_eq!(files(tmp.path()), 0);
    }

    #[test]
    fn only_a_lock_of_a_dead_server_is_taken_over() {
        let tmp = tempfile::tempdir().unwrap();
        check_folder(&tmp.path().join(".X11-unix")).unwrap();
        let mut child = Command::new("true").spawn().unwrap();
        child.wait().unwrap();
        let lock = |number: u32, text: &str| {
            fs::write(tmp.path().join(format!(".X{number}-lock")), text).unwrap();
        };
        lock(0, "");
        lock(1, "       abc\n");
        lock(2, "         0\n");
        lock(3, &format!("{:>10}\n", 1));
        lock(4, &format!("{:>10}\n", child.id()));
        fs::write(tmp.path().join(".X11-unix/X4"), "").unwrap();
        assert_eq!(Display::claim(tmp.path()).unwrap().number, 4);
    }

    #[test]
    fn a_folder_that_others_control_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let folder = tmp.path().join(".X11-unix");
        fs::create_dir(&folder).unwrap();
        fs::set_permissions(&folder, Permissions::from_mode(0o777)).unwrap();
        assert!(Display::claim(tmp.path()).is_err());
        fs::set_permissions(&folder, Permissions::from_mode(0o1777)).unwrap();
        Display::claim(tmp.path()).unwrap();
        fs::remove_dir(&folder).unwrap();
        std::os::unix::fs::symlink("/tmp", &folder).unwrap();
        assert!(Display::claim(tmp.path()).is_err());
    }
}
