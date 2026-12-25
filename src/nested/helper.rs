//! The process that talks to D-Bus, see src/helper/main.rs. It says when the
//! computer wants to sleep and when a program asks to keep the screen on.
use super::Host;
use smithay::reexports::calloop::{
    Interest, LoopHandle, Mode, PostAction, RegistrationToken, generic::Generic,
};
use std::{
    io::{self, Read, Write},
    os::{fd::OwnedFd, unix::net::UnixStream},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

const RESTARTS: usize = 3;
const WINDOW: Duration = Duration::from_secs(60);

pub(super) struct Helper {
    sources: LoopHandle<'static, Host>,
    running: Option<Running>,
    wanted: bool,
    /// When it failed recently, to give up on one that keeps failing.
    failures: Vec<Instant>,
    /// Sleep waits for an answer.
    sleeping: bool,
    /// An unlock before the computer wakes up is followed by another lock, but
    /// only once. A lost message must never lock someone out for good.
    relock: bool,
    stay_awake: bool,
}

struct Running {
    /// Told to end, so it says nothing about a later wish.
    closing: bool,
    child: Child,
    socket: UnixStream,
    source: RegistrationToken,
}

impl Helper {
    pub fn new(sources: LoopHandle<'static, Host>) -> Self {
        Self {
            sources,
            running: None,
            wanted: false,
            failures: Vec::new(),
            sleeping: false,
            relock: false,
            stay_awake: false,
        }
    }

    pub fn stay_awake(&self) -> bool {
        self.stay_awake
    }

    fn start(&mut self) -> io::Result<()> {
        let program = std::env::current_exe()?.with_file_name("wadi-helper");
        let (socket, theirs) = UnixStream::pair()?;
        socket.set_nonblocking(true)?;
        close_fds::set_fds_cloexec_threadsafe(3, &[]);
        let child = Command::new(program)
            .stdin(OwnedFd::from(theirs))
            .stdout(Stdio::null())
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("WAYLAND_SOCKET")
            .env_remove("DISPLAY")
            .spawn()?;
        let events = Generic::new(socket.try_clone()?, Interest::READ, Mode::Level);
        let source = self
            .sources
            .insert_source(events, |_, socket, host| {
                let mut bytes = [0; 16];
                match (&**socket).read(&mut bytes) {
                    Ok(0) => {
                        host.helper.forget();
                        return Ok(PostAction::Remove);
                    }
                    Ok(n) => bytes[..n].iter().for_each(|&byte| host.heard(byte)),
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    Err(_) => {
                        host.helper.forget();
                        return Ok(PostAction::Remove);
                    }
                }
                Ok(PostAction::Continue)
            })
            .map_err(|e| io::Error::other(e.to_string()))?;
        self.running = Some(Running {
            closing: false,
            child,
            socket,
            source,
        });
        Ok(())
    }

    /// What it said ends with it. Its hold on sleep is already gone.
    fn forget(&mut self) {
        self.sleeping = false;
        self.relock = false;
        self.stay_awake = false;
    }
}

impl Host {
    pub(super) fn want_helper(&mut self, wanted: bool) {
        self.helper.wanted = wanted;
        if !wanted {
            if let Some(running) = &mut self.helper.running {
                running.closing = true;
                // It exits at the end of its input, and reap() collects it.
                let _ = running.socket.shutdown(std::net::Shutdown::Both);
                self.helper.forget();
            }
        } else if self.helper.running.is_none() {
            self.start_helper();
        }
    }

    fn start_helper(&mut self) {
        if let Err(error) = self.helper.start() {
            diagnostic!(
                "wadi-nested: cannot start wadi-helper, so sleep will not wait for a lock: {error}"
            );
        }
    }

    /// Call after SIGCHLD.
    pub(super) fn reap_helper(&mut self) {
        let Some(running) = &mut self.helper.running else {
            return;
        };
        let Ok(Some(status)) = running.child.try_wait() else {
            return;
        };
        let (source, closing) = (running.source, running.closing);
        self.helper.running = None;
        self.helper.sources.remove(source);
        self.helper.forget();
        // It ends well when it has no bus to talk to, or nothing to do.
        if !self.helper.wanted || self.stop {
            return;
        }
        if closing {
            self.start_helper();
        } else if !status.success() {
            let now = Instant::now();
            let failures = &mut self.helper.failures;
            failures.retain(|at| now.duration_since(*at) < WINDOW);
            if failures.len() >= RESTARTS {
                diagnostic!(
                    "wadi-nested: wadi-helper keeps failing, so sleep will not wait for a lock"
                );
                return;
            }
            failures.push(now);
            diagnostic!("wadi-nested: wadi-helper exited with {status}, starting it again");
            self.start_helper();
        }
    }

    fn heard(&mut self, byte: u8) {
        match byte {
            b'S' => {
                self.helper.sleeping = true;
                if self.away.before_sleep() {
                    self.lock_screen();
                    self.helper.relock = self.screen.is_some() || self.locker_running();
                }
            }
            b'W' => {
                self.helper.sleeping = false;
                self.helper.relock = false;
                // Whoever woke the computer is here, unless it woke by itself
                // under a closed lid. Opening that comes with its own event.
                if !self.lid.alone {
                    self.idle.touched = true;
                    self.power.wake(&self.outputs.heads);
                }
            }
            b'I' => self.helper.stay_awake = true,
            b'R' => self.helper.stay_awake = false,
            _ => {}
        }
    }

    /// Runs after drawing, because that can be what confirms the lock.
    pub(super) fn answer_sleep(&mut self) {
        if self.helper.relock && self.screen.is_none() && !self.locker_running() {
            // Unlocked too early, or the program died before it could lock.
            self.helper.relock = false;
            self.lock_screen();
        }
        if !self.helper.sleeping {
            return;
        }
        let ready = match &self.screen {
            // Nothing of Wadi is visible without a display or from another
            // console, and what comes next is black.
            Some(screen) => {
                !screen.unconfirmed()
                    || !self.active
                    || self.outputs.heads.is_empty()
                    // Nobody is left to confirm it to. The screen stays black.
                    || !(screen.owned() || self.locker_running())
            }
            None => !self.locker_running(),
        };
        if !ready {
            return;
        }
        if self.screen.is_none() && self.away.before_sleep() {
            diagnostic!("wadi-nested: the computer sleeps without a lock");
        }
        self.helper.sleeping = false;
        if let Some(running) = &self.helper.running {
            // A helper that is gone holds nothing back.
            let _ = (&running.socket).write(b"G");
        }
    }
}
