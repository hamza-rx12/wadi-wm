//! One anonymous, ordered packet socket per child. The host end never waits
//! for bytes. Only the worker blocks on its private end.
use super::{
    Input, Profile, Runner, Snapshot,
    restore::Restore,
    wire::{Message, Reply, Request, Stamp},
};
use crate::config::Setup;
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    net::{AddressFamily, SocketFlags, SocketType, socketpair},
};
use serde::{Serialize, de::DeserializeOwned};
use std::{
    collections::VecDeque,
    io,
    os::{fd::AsFd, unix::net::UnixDatagram},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

const LIMIT: usize = 64 * 1024;
pub(super) const QUEUE: usize = 128;

struct Channel {
    socket: UnixDatagram,
    bytes: Box<[u8]>,
    #[cfg(test)]
    sent: (u128, usize),
    #[cfg(test)]
    received: (u128, usize),
}
impl Channel {
    fn new(socket: UnixDatagram) -> Self {
        Self {
            socket,
            #[cfg(test)]
            sent: (0, 0),
            #[cfg(test)]
            received: (0, 0),
            bytes: vec![0; LIMIT + 1].into_boxed_slice(),
        }
    }
    fn send(&mut self, packet: &impl Serialize) -> io::Result<()> {
        #[cfg(test)]
        let start = Instant::now();
        let bytes =
            postcard::to_slice(packet, &mut self.bytes[..LIMIT]).map_err(io::Error::other)?;
        #[cfg(test)]
        {
            self.sent = (start.elapsed().as_nanos(), bytes.len());
        }
        if self.socket.send(bytes)? != bytes.len() {
            return Err(io::Error::other("short WM packet"));
        }
        Ok(())
    }
    fn recv<T: DeserializeOwned>(&mut self) -> io::Result<T> {
        let len = self.socket.recv(&mut self.bytes)?;
        if len == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        if len > LIMIT {
            return Err(io::Error::other("oversized WM packet"));
        }
        #[cfg(test)]
        let start = Instant::now();
        let (value, rest) =
            postcard::take_from_bytes(&self.bytes[..len]).map_err(io::Error::other)?;
        #[cfg(test)]
        {
            self.received = (start.elapsed().as_nanos(), len);
        }
        if !rest.is_empty() {
            return Err(io::Error::other("trailing WM data"));
        }
        Ok(value)
    }
}

pub fn serve(path: Option<&Path>, defaults: bool, setup: Option<Setup>) -> crate::Result<()> {
    let socket = UnixDatagram::from(io::stdin().as_fd().try_clone_to_owned()?);
    let mut channel = Channel::new(socket);
    let (mut runner, profile) = Runner::open(path, defaults, setup.as_ref())?;
    let mut profile: Option<Profile> = Some(profile);
    let mut expected = Stamp {
        session: u64::from(std::process::id()),
        sequence: 1,
    };
    loop {
        let request: Request = match channel.recv() {
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
            other => other?,
        };
        if request.stamp != expected {
            return Err("unexpected WM transaction".into());
        }
        let result = (|| {
            if let Some(restore) = request.restore {
                runner.resume(restore, defaults)?;
            }
            let batch = request
                .batch
                .iter()
                .map(Message::decode)
                .collect::<Result<Vec<_>, _>>()?;
            runner.apply(&batch)?;
            Snapshot::encode(runner.active.decisions(), runner.drag)
        })();
        // Only the first reply has it, also if a later one replaced it.
        let first = profile.take();
        channel.send(&Reply {
            #[cfg(feature = "nested-fixture")]
            calls: crate::fixture::calls(),
            stop: runner.stop,
            launches: std::mem::take(&mut runner.launches),
            asks: std::mem::take(&mut runner.asks),
            state: std::mem::take(&mut runner.state),
            fullscreen: runner.fullscreen.drain(..).map(|id| id.0).collect(),
            stamp: expected,
            result,
            profile: runner.profile.take().or(first),
            report: runner.report.take(),
        })?;
        expected.sequence += 1;
    }
}

pub(super) struct Worker {
    channel: Channel,
    child: Option<Child>,
    stamp: Stamp,
    /// How long an answer may take.
    limit: Duration,
    deadline: Option<Instant>,
    pending: VecDeque<Input>,
}

fn limit() -> Duration {
    // A test that holds the worker cannot hurry on a busy computer.
    #[cfg(feature = "nested-fixture")]
    if let Ok(seconds) = std::env::var("WADI_NESTED_PATIENCE") {
        return Duration::from_secs(seconds.parse().expect("seconds"));
    }
    Duration::from_secs(2)
}

/// This program, also after an update replaced its file. The old version keeps
/// running then, and the worker must match it.
fn program() -> io::Result<PathBuf> {
    let path = std::env::current_exe()?;
    Ok(if replaced(&path) {
        RUNNING.into()
    } else {
        path
    })
}

const RUNNING: &str = "/proc/self/exe";

/// Whether the running program is no longer the file at this path.
fn replaced(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let id = |path: &Path| std::fs::metadata(path).map(|m| (m.dev(), m.ino())).ok();
    id(path) != id(Path::new(RUNNING))
}

impl Worker {
    pub fn start(path: Option<&Path>, defaults: bool, setup: Option<&Setup>) -> io::Result<Self> {
        let (parent, child) = socketpair(
            AddressFamily::UNIX,
            SocketType::SEQPACKET,
            SocketFlags::CLOEXEC,
            None,
        )?;
        let socket = UnixDatagram::from(parent);
        socket.set_nonblocking(true)?;
        let mut cmd = Command::new(program()?);
        #[cfg(not(test))]
        {
            cmd.arg("--internal-worker");
            if defaults {
                cmd.arg("--defaults");
            }
            if let Some(path) = path {
                cmd.arg("--config").arg(path);
            }
            if let Some(setup) = setup {
                cmd.args(["--setup", &setup.named, &setup.running]);
            }
        }
        #[cfg(test)]
        {
            cmd.args(["--exact", "wm::ipc::tests::worker_process"])
                .env("WADI_CHILD_TEST", "1");
            if let Some(path) = path {
                cmd.env("WADI_TEST_PROFILE", path);
            }
            if defaults {
                cmd.env("WADI_TEST_DEFAULTS", "1");
            }
            if let Some(setup) = setup {
                cmd.env("WADI_TEST_NAMED", &setup.named);
                cmd.env("WADI_TEST_RUNNING", &setup.running);
            }
        }
        // Mesa may open inheritable renderer descriptors after initial startup.
        // Keep host handles open, but exclude them from a replacement worker.
        // Command installs the private socket as stdin before exec.
        close_fds::set_fds_cloexec_threadsafe(3, &[]);
        let child = cmd
            .stdin(Stdio::from(child))
            .stdout(Stdio::null())
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("WAYLAND_SOCKET")
            .env_remove("DISPLAY")
            .spawn()?;
        let session = child.id().into();
        Ok(Self {
            child: Some(child),
            stamp: Stamp {
                session,
                sequence: 0,
            },
            channel: Channel::new(socket),
            limit: limit(),
            deadline: None,
            pending: VecDeque::new(),
        })
    }
    pub fn socket(&self) -> &UnixDatagram {
        &self.channel.socket
    }
    #[cfg(feature = "nested-fixture")]
    pub fn status(&self) -> (u64, usize, bool) {
        (self.stamp.sequence, self.pending.len(), self.busy())
    }
    pub fn fence(&self) -> Option<u64> {
        self.busy()
            .then_some(self.stamp.sequence + self.pending.len() as u64)
    }
    pub fn busy(&self) -> bool {
        self.deadline.is_some()
    }
    pub fn remaining(&self) -> Option<Duration> {
        self.deadline
            .map(|at| at.saturating_duration_since(Instant::now()))
    }
    /// Whether the answer is late. One that waits to be read is not: opening
    /// displays and input devices can keep the host away for longer than that.
    pub fn overdue(&self) -> bool {
        let answered = || {
            let mut fds = [PollFd::new(&self.channel.socket, PollFlags::IN)];
            poll(&mut fds, Some(&Timespec::default())).is_ok_and(|ready| ready > 0)
        };
        self.remaining().is_some_and(|left| left.is_zero()) && !answered()
    }
    pub fn send(&mut self, batch: &[Input]) -> Result<(), String> {
        self.request(None, batch)
    }
    pub fn restore(&mut self, restore: Restore, batch: &[Input]) -> Result<(), String> {
        self.request(Some(restore), batch)
    }
    fn request(&mut self, restore: Option<Restore>, batch: &[Input]) -> Result<(), String> {
        if self.busy() {
            return Err("WM transaction already pending".into());
        }
        self.stamp.sequence += 1;
        let batch = batch
            .iter()
            .cloned()
            .map(Message::encode)
            .collect::<Result<_, _>>()?;
        self.channel
            .send(&Request {
                stamp: self.stamp,
                restore,
                batch,
            })
            .map_err(|e| e.to_string())?;
        self.deadline = Some(Instant::now() + self.limit);
        Ok(())
    }
    pub fn submit(&mut self, input: Input) -> Result<(), String> {
        if !self.busy() {
            return self.send(&[input]);
        }
        // Deltas are cumulative from the press. Never fold across a lifecycle,
        // binding, release or another grab.
        if let Input::Drag { id, .. } = input
            && let Some(last @ Input::Drag { .. }) = self.pending.back_mut()
            && matches!(*last,Input::Drag{id:old,..} if old==id)
        {
            *last = input;
            return Ok(());
        }
        if self.pending.len() >= QUEUE {
            return Err("WM queue exhausted".into());
        }
        self.pending.push_back(input);
        Ok(())
    }
    pub fn receive(&mut self) -> Result<Option<(Reply, bool)>, String> {
        let reply: Reply = match self.channel.recv() {
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(None),
            Err(e) => return Err(e.to_string()),
            Ok(reply) => reply,
        };
        if !self.busy() || reply.stamp != self.stamp {
            return Err("stale or unsolicited WM reply".into());
        }
        self.deadline = None;
        // A newer live inventory already excludes retired surfaces. Acknowledge
        // the sequence but never publish a snapshot against the wrong inventory.
        let obsolete = self
            .pending
            .iter()
            .any(|e| matches!(e, Input::Change(_) | Input::Open(..)));
        if let Some(next) = self.pending.pop_front() {
            self.send(&[next])?;
        }
        Ok(Some((reply, obsolete)))
    }
    pub fn terminate(&mut self) -> Option<Child> {
        let mut child = self.child.take()?;
        let _ = child.kill();
        Some(child)
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        // Normal runtime retirement is reaped by SIGCHLD. Only wait at teardown.
        if let Some(mut child) = self.terminate() {
            let _ = child.wait();
        }
    }
}

#[cfg(test)]
mod tests;
