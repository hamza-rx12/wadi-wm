//! Explicitly opt-in, single-client virtual KMS lab. No input or lock globals.
#![forbid(unsafe_code)]
// This lab draws no effects, but shares its painter with wadi-nested.
#[allow(dead_code)]
#[path = "../effects.rs"]
mod effects;
mod kms;
mod shell;
#[path = "../xdg.rs"]
mod xdg;

use kms::{Card, Choice};
use rustix::event::{PollFd, PollFlags, poll};
use shell::{ClientState, Host};
use smithay::reexports::wayland_server::{
    Display, ListeningSocket, Resource, protocol::wl_callback::WlCallback,
};
use std::{
    io::{self, Read},
    sync::Arc,
    time::{Duration, Instant},
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn flip_timeout(elapsed: Option<Duration>) -> Result<Option<Duration>> {
    match elapsed {
        None => Ok(None),
        Some(age) if age < Duration::from_secs(3) => Ok(Some(Duration::from_secs(3) - age)),
        _ => Err("page flip timed out".into()),
    }
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let choice = match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["--virtual-lab"] => Some(Choice::default()),
        ["--virtual-lab", renderer] => Choice::parse(renderer),
        _ => None,
    }
    .ok_or("usage: wadi-direct --virtual-lab [--renderer=auto|gles|pixman]")?;
    let mut card = Card::acquire(choice, None, true)?;
    let route = card.routes(1)?[0].ok_or("disconnected output")?;
    let mut kms = card.start(route)?;
    let root = tempfile::Builder::new()
        .prefix("wadi-direct-")
        .tempdir_in("/tmp")?;
    let path = root.path().join("wayland-0");
    let socket = ListeningSocket::bind_absolute(path.clone())?;
    let mut display = Display::new()?;
    let mut host = Host::new(&display.handle(), kms.mode);
    let start = Instant::now();
    let mut pending: Option<(Instant, Vec<WlCallback>)> = None;
    let mut stdin = io::stdin();
    let mut stopping = false;
    println!("WAYLAND_DISPLAY={}", path.display());
    loop {
        if pending.is_none() {
            if stopping {
                break;
            }
            if host.dirty {
                shell::submit(&mut card.painter, &mut kms, host.root())?;
                pending = Some((Instant::now(), host.take_callbacks()));
                host.dirty = false;
            }
        }
        display.flush_clients()?;
        let timeout = flip_timeout(pending.as_ref().map(|(sent, _)| sent.elapsed()))?
            .map(TryInto::try_into)
            .transpose()?;
        let mut fds = [
            PollFd::new(&card, PollFlags::IN),
            PollFd::new(&socket, PollFlags::IN),
            PollFd::new(&display, PollFlags::IN),
            PollFd::new(&stdin, PollFlags::IN),
        ];
        // After EOF or quit only drain the outstanding flip. EOF stays readable.
        let active = if stopping {
            &mut fds[..1]
        } else {
            &mut fds[..]
        };
        if poll(active, timeout.as_ref())? == 0 {
            return Err("page flip timed out".into());
        }
        let [drm, accept, requests, control] = fds.map(|fd| fd.revents());
        for (source, events) in [("DRM", drm), ("listener", accept), ("display", requests)] {
            if events.intersects(PollFlags::ERR | PollFlags::HUP | PollFlags::NVAL) {
                return Err(format!("{source} poll failure: {events:?}").into());
            }
        }
        if drm.contains(PollFlags::IN) && matching_flip(route.crtc, card.flips()?)? {
            let (_, callbacks) = pending.take().ok_or("unsolicited page flip")?;
            println!("flip callbacks={}", callbacks.len());
            for callback in callbacks {
                if callback.is_alive() {
                    callback.done(start.elapsed().as_millis() as u32)
                }
            }
        }
        if stopping {
            continue;
        }
        if !control.is_empty() {
            let mut byte = [0];
            stopping = stdin.read(&mut byte)? == 0 || byte[0] == b'q';
        }
        if !stopping
            && accept.contains(PollFlags::IN)
            && let Some(client) = socket.accept()?
        {
            display
                .handle()
                .insert_client(client, Arc::new(ClientState::default()))?;
        }
        if !stopping && requests.contains(PollFlags::IN) {
            display.dispatch_clients(&mut host)?;
        }
    }
    Ok(())
}

fn matching_flip<T: Eq>(expected: T, mut flips: impl Iterator<Item = T>) -> Result<bool> {
    match flips.next() {
        None => Ok(false),
        Some(id) if id == expected && flips.next().is_none() => Ok(true),
        _ => Err("unexpected DRM page flip".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_flip_on_the_selected_controller_completes_a_submission() {
        assert!(!matching_flip(40, [].into_iter()).unwrap());
        assert!(matching_flip(40, [40].into_iter()).unwrap());
        assert!(matching_flip(40, [41].into_iter()).is_err());
        assert!(matching_flip(40, [40, 40].into_iter()).is_err());
    }

    #[test]
    fn only_an_outstanding_flip_has_a_deadline() {
        assert_eq!(flip_timeout(None).unwrap(), None);
        assert_eq!(
            flip_timeout(Some(Duration::from_secs(2))).unwrap(),
            Some(Duration::from_secs(1))
        );
        assert!(flip_timeout(Some(Duration::from_secs(3))).is_err());
    }
}
