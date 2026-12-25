//! The seat manager owns the display and input devices. It lends them to
//! Wadi while its console is in front and takes them back without asking.
use super::{Host, Result};
use smithay::{
    backend::session::{
        Event, Session,
        libseat::{Error, LibSeatSession, LibSeatSessionNotifier},
    },
    reexports::{
        calloop::{
            self, Dispatcher, EventLoop, EventSource, LoopHandle, Poll, PostAction, Readiness,
            Token, TokenFactory,
        },
        rustix::fs::OFlags,
    },
};
use std::{
    os::fd::OwnedFd,
    panic::{AssertUnwindSafe, catch_unwind},
    path::Path,
    time::{Duration, Instant},
};

/// Consecutive wakes without news that make the seat manager suspect.
const SUSPECT: u32 = 16;

/// Notices a seat manager that went away. libseat then wakes its caller
/// forever and reports nothing, until a request fails. After that Smithay
/// 0.7.1 panics. That ends this session, but through the normal exit path.
struct Notifier {
    seat: LibSeatSessionNotifier,
    quiet: u32,
}

impl EventSource for Notifier {
    type Event = Event;
    type Metadata = ();
    type Ret = ();
    type Error = Error;

    fn process_events<F>(
        &mut self,
        readiness: Readiness,
        token: Token,
        mut callback: F,
    ) -> std::result::Result<PostAction, Error>
    where
        F: FnMut(Event, &mut ()),
    {
        self.quiet += 1;
        if self.quiet == SUSPECT {
            self.quiet = 0;
            // No manager lends this device. Only a missing one breaks libseat.
            let _ = self
                .seat
                .session()
                .open(Path::new("/dev/null"), OFlags::RDWR);
        }
        // Nothing is used after a failure, so a half finished call is harmless.
        catch_unwind(AssertUnwindSafe(|| {
            self.seat.process_events(readiness, token, |event, unit| {
                self.quiet = 0;
                callback(event, unit)
            })
        }))
        .unwrap_or_else(|_| {
            eprintln!("the seat manager is gone");
            Err(Error::SessionLost)
        })
    }
    fn register(&mut self, poll: &mut Poll, tokens: &mut TokenFactory) -> calloop::Result<()> {
        self.seat.register(poll, tokens)
    }
    fn reregister(&mut self, poll: &mut Poll, tokens: &mut TokenFactory) -> calloop::Result<()> {
        self.seat.reregister(poll, tokens)
    }
    fn unregister(&mut self, poll: &mut Poll) -> calloop::Result<()> {
        self.seat.unregister(poll)
    }
}

/// Join the seat and wait until its devices may be opened.
pub(super) fn open(sources: &LoopHandle<'_, Host>) -> Result<LibSeatSession> {
    let (session, notifier) = LibSeatSession::new()?;
    let mut notifier = Notifier {
        seat: notifier,
        quiet: 0,
    };
    if !session.is_active() {
        let mut waiting = EventLoop::<bool>::try_new()?;
        let source = Dispatcher::new(notifier, |event, _, active: &mut bool| {
            *active = matches!(event, Event::ActivateSession);
        });
        let token = waiting.handle().register_dispatcher(source.clone())?;
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut active = false;
        while !active {
            let left = deadline
                .checked_duration_since(Instant::now())
                .ok_or("the seat manager did not activate this session")?;
            waiting.dispatch(left, &mut active)?;
        }
        waiting.handle().remove(token);
        notifier = source.into_source_inner();
    }
    sources
        .insert_source(notifier, |event, _, host| match event {
            // The devices are already revoked. Drop input before anything
            // else in this wake can use it.
            Event::PauseSession => {
                host.seat_returned = false;
                host.activate(false);
            }
            Event::ActivateSession => host.seat_returned = true,
        })
        .map_err(|e| e.error)?;
    Ok(session)
}

pub(super) fn device(session: &mut LibSeatSession, path: &Path) -> Result<OwnedFd> {
    Ok(session.open(path, OFlags::RDWR | OFlags::CLOEXEC | OFlags::NONBLOCK)?)
}
