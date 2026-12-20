//! Block on Wayland and a signal self-pipe. No polling interval or worker.
use super::{Manager, State};
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    io::Errno,
};
use signal_hook::{
    consts::{SIGCHLD, SIGHUP, SIGINT, SIGTERM},
    iterator::{backend::SignalDelivery, exfiltrator::SignalOnly},
};
use std::{
    error::Error,
    io::ErrorKind,
    os::unix::net::UnixStream,
    path::Path,
    process::{Child, Command, Stdio},
};
use wayland_client::{EventQueue, backend::WaylandError};

pub(super) fn drive(
    queue: &mut EventQueue<State>,
    manager: &Manager,
    state: &mut State,
    file: Option<&Path>,
) -> Result<(), Box<dyn Error>> {
    let (rx, tx) = UnixStream::pair()?;
    let mut signals =
        SignalDelivery::with_pipe(rx, tx, SignalOnly, [SIGCHLD, SIGHUP, SIGINT, SIGTERM])?;
    let mut children = Vec::new();
    let mut sent_stop = false;
    loop {
        queue.dispatch_pending(state)?;
        if let Some(result) = state.result {
            queue.flush()?;
            return result.map_err(Into::into);
        }
        if state.stopping && !sent_stop {
            manager.stop();
            sent_stop = true;
        }

        // Only request write readiness when the outgoing buffer is full.
        let mut interest = PollFlags::IN;
        match queue.flush() {
            Ok(()) => {
                state
                    .config
                    .dispatch_observers(!state.locked && !state.stopping);
                if std::mem::take(&mut state.reload) && !state.stopping {
                    match super::Config::load(file) {
                        Ok(config) => {
                            state.replacement = Some(config);
                            manager.manage_dirty();
                            continue;
                        }
                        Err(e) => {
                            diagnostic!("wadi: reload failed, keeping previous configuration: {e}")
                        }
                    }
                }
                for argv in state.launches.drain(..) {
                    launch(&argv, &mut children);
                }
            }
            Err(WaylandError::Io(e)) if e.kind() == ErrorKind::WouldBlock => {
                interest |= PollFlags::OUT
            }
            Err(WaylandError::Io(e)) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.into()),
        }
        let Some(guard) = queue.prepare_read() else {
            continue;
        };
        let mut fds = [
            PollFd::from_borrowed_fd(guard.connection_fd(), interest),
            PollFd::new(signals.get_read(), PollFlags::IN),
        ];
        let timeout = state
            .deadline
            .map(|deadline| {
                Timespec::try_from(deadline.saturating_duration_since(std::time::Instant::now()))
            })
            .transpose()?;
        match poll(&mut fds, timeout.as_ref()) {
            Ok(0) => {
                // Consume the deadline before requesting work. Only render_start
                // can rearm it, so a slow compositor cannot build a timer backlog.
                state.deadline = None;
                if !state.stopping {
                    manager.manage_dirty();
                }
                continue;
            }
            Ok(_) => {}
            Err(Errno::INTR) => continue,
            Err(e) => return Err(e.into()),
        }
        let wayland = fds[0].revents();
        let signaled = !fds[1].revents().is_empty();
        if wayland.intersects(PollFlags::IN | PollFlags::ERR | PollFlags::HUP) {
            match guard.read() {
                Ok(_) => {}
                Err(WaylandError::Io(e))
                    if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {}
                Err(e) => return Err(e.into()),
            }
        }
        if signaled {
            for signal in signals.pending() {
                match signal {
                    SIGHUP => state.reload = true,
                    SIGCHLD => reap(&mut children, state.trace),
                    SIGINT | SIGTERM => state.stopping = true,
                    _ => {}
                }
            }
        }
    }
}

fn launch(argv: &[String], children: &mut Vec<Child>) {
    let Some((program, args)) = argv.split_first() else {
        return;
    };
    match Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .spawn()
    {
        Ok(child) => children.push(child),
        Err(e) => diagnostic!("wadi: starting {program:?}: {e}"),
    }
}

fn reap(children: &mut Vec<Child>, trace: bool) {
    children.retain_mut(|child| match child.try_wait() {
        Ok(None) => true,
        Ok(Some(status)) => {
            if trace || !status.success() {
                diagnostic!("wadi: child {} exited with {status}", child.id());
            }
            false
        }
        Err(e) => {
            diagnostic!("wadi: waiting for child {}: {e}", child.id());
            false
        }
    });
}
