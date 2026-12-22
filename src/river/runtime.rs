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
    time::{Duration, Instant},
};
use wayland_client::{EventQueue, backend::WaylandError};

const FRAME_INTERVAL: Duration = Duration::from_nanos(16_666_667);

impl State {
    fn next_deadline(&self) -> Option<Instant> {
        if self.stopping || self.manage_requested {
            return None;
        }
        self.motion_frame
            .map(|at| at + FRAME_INTERVAL)
            .into_iter()
            .chain(self.held.as_ref().map(|k| k.next))
            .min()
    }

    fn request_manage(&mut self, manager: &Manager) {
        // One pending manage_start can serve a reload, a held key and
        // animation together. Do not queue more work while River is busy.
        if !self.manage_requested && !self.stopping {
            manager.manage_dirty();
            self.manage_requested = true;
        }
    }
}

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
                let active = !state.locked && !state.stopping;
                if let Some(mut previous) = state.retired.take() {
                    previous.dispatch_observers(active);
                }
                state.config.dispatch_observers(active);
                if std::mem::take(&mut state.reload) && !state.stopping {
                    match super::Config::load(file) {
                        Ok(config) => {
                            state.replacement = Some(config);
                            state.request_manage(manager);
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
            .next_deadline()
            .map(|deadline| Timespec::try_from(deadline.saturating_duration_since(Instant::now())))
            .transpose()?;
        match poll(&mut fds, timeout.as_ref()) {
            Ok(0) => {
                // Don't enqueue an action here. Input that arrives before
                // manage_start can still cancel a held shortcut.
                state.request_manage(manager);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::river::{protocol::river_xkb_binding_v1::RiverXkbBindingV1, seat::HeldKey};
    use wayland_client::{Connection, Proxy};

    #[test]
    fn share_a_timer_and_drop_a_retired_binding_before_it_can_repeat() {
        let mut state = State::default();
        assert_eq!(state.next_deadline(), None);
        let now = Instant::now();
        let later = now + FRAME_INTERVAL;
        state.motion_frame = Some(now);
        let (socket, _peer) = UnixStream::pair().unwrap();
        let conn = Connection::from_socket(socket).unwrap();
        state.held = Some(HeldKey {
            binding: RiverXkbBindingV1::inert(conn.backend().downgrade()),
            next: now,
        });
        assert_eq!(state.next_deadline(), Some(now));
        state.manage_requested = true;
        assert_eq!(state.next_deadline(), None);
        state.manage_requested = false;
        state.repeat_if_due(true);
        assert!(state.held.is_none() && state.pending.is_empty());
        assert_eq!(state.next_deadline(), Some(later));
        state.stopping = true;
        assert_eq!(state.next_deadline(), None);
    }
}
