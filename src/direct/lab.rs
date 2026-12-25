//! Dedicated input guest. The serial service owns activation, independently of policy.
use super::{Host, Result};
#[path = "heads.rs"]
mod heads;
use crate::kms::Choice;
use heads::Heads;
use smithay::{
    backend::{
        input::{AbsolutePositionEvent, Event, InputEvent},
        libinput::LibinputInputBackend,
    },
    reexports::{
        calloop::{Interest, LoopHandle, Mode, PostAction, RegistrationToken, generic::Generic},
        input::{Libinput, LibinputInterface},
    },
};
use std::{
    fs, io,
    os::fd::OwnedFd,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

struct Devices(Vec<PathBuf>);
impl LibinputInterface for Devices {
    fn open_restricted(&mut self, path: &Path, flags: i32) -> std::result::Result<OwnedFd, i32> {
        use rustix::fs::{Mode, OFlags, open};
        if !self.0.iter().any(|p| p == path) {
            return Err(rustix::io::Errno::ACCESS.raw_os_error());
        }
        open(
            path,
            OFlags::from_bits_retain(flags as _) | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|e| e.raw_os_error())
    }
    fn close_restricted(&mut self, fd: OwnedFd) {
        drop(fd)
    }
}

// One keyboard, and at least one of an absolute and a relative pointer.
fn devices() -> Result<Vec<PathBuf>> {
    let mut found = [None, None, None];
    for entry in fs::read_dir("/sys/class/input")? {
        let path = entry?.path();
        let Some(name) = path
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| s.starts_with("event"))
        else {
            continue;
        };
        let driver = path.join("device/device/driver");
        if !driver
            .canonicalize()
            .is_ok_and(|p| p.ends_with("virtio_input"))
        {
            continue;
        }
        let index = match fs::read_to_string(path.join("device/name"))?.trim() {
            "QEMU Virtio Keyboard" => 0,
            "QEMU Virtio Tablet" => 1,
            "QEMU Virtio Mouse" => 2,
            _ => return Err("unexpected virtual input device".into()),
        };
        if found[index]
            .replace(Path::new("/dev/input").join(name))
            .is_some()
        {
            return Err("ambiguous virtual input".into());
        }
    }
    if found[0].is_none() || (found[1].is_none() && found[2].is_none()) {
        return Err("missing virtual keyboard or pointer".into());
    }
    Ok(found.into_iter().flatten().collect())
}

// A fresh path context per activation closes both event descriptors on
// removal. Never resume an old queue or forward a release without its press.
fn connect(sources: &LoopHandle<'_, Host>) -> Result<RegistrationToken> {
    let paths = devices()?;
    let mut context = Libinput::new_from_path(Devices(paths.clone()));
    for path in paths {
        context
            .path_add_device(path.to_str().ok_or("invalid input path")?)
            .ok_or("libinput rejected device")?;
    }
    let backend = LibinputInputBackend::new(context);
    let mut keys = Vec::new();
    Ok(sources
        .insert_source(backend, move |event, _, host| {
            if !host.active {
                return;
            }
            match event {
                InputEvent::DeviceRemoved { .. } => host.activate(false),
                InputEvent::Keyboard { event } => {
                    use smithay::backend::input::{KeyState, KeyboardKeyEvent};
                    let code = event.key_code();
                    if transition(&mut keys, code, event.state() == KeyState::Pressed) {
                        host.key(code, event.state(), event.time_msec());
                    }
                }
                InputEvent::PointerMotionAbsolute { event } => {
                    let size = host.outputs.size;
                    if size.is_empty() {
                        return;
                    }
                    host.motion(
                        (
                            event.x_transformed(size.w).clamp(0., f64::from(size.w - 1)),
                            event.y_transformed(size.h).clamp(0., f64::from(size.h - 1)),
                        )
                            .into(),
                        event.time_msec(),
                    );
                }
                other => host.input(other),
            }
        })
        .map_err(|e| e.error)?)
}

pub(super) enum Probe {
    Resume,
    Hold,
    Release,
    Inspect,
}

pub(super) struct Lab {
    heads: Heads,
    input: Option<RegistrationToken>,
}
impl Lab {
    pub fn new(sources: &LoopHandle<'_, Host>, choice: Choice) -> Result<Self> {
        let heads = Heads::new(sources, choice)?;
        sources.insert_source(
            Generic::new(io::stdin(), Interest::READ, Mode::Level),
            |_, _, host| {
                let mut byte = [0];
                match rustix::io::read(io::stdin(), &mut byte)? {
                    0 => {
                        host.stop = true;
                        return Ok(PostAction::Remove);
                    }
                    _ => match byte[0] {
                        b'p' => host.activate(false),
                        b'r' => host.display_probe = Some(Probe::Resume),
                        b'q' => host.stop = true,
                        b'd' => host.display_probe = Some(Probe::Hold),
                        b'c' => host.display_probe = Some(Probe::Release),
                        b's' => host.display_probe = Some(Probe::Inspect),
                        _ => return Err(io::Error::other("invalid guest control")),
                    },
                }
                Ok(PostAction::Continue)
            },
        )?;
        Ok(Self { heads, input: None })
    }
    pub fn resume(&mut self, host: &mut Host, sources: &LoopHandle<'_, Host>) -> Result<()> {
        self.heads.resume(host)?;
        self.input = Some(connect(sources)?);
        host.activate(true);
        println!("seat active");
        Ok(())
    }
    pub fn update(
        &mut self,
        host: &mut Host,
        sources: &LoopHandle<'_, Host>,
        start: Instant,
    ) -> Result<()> {
        if host.stop && host.active {
            host.activate(false);
        }
        if !host.active
            && let Some(token) = self.input.take()
        {
            sources.remove(token);
            self.heads.pause(host);
            println!("seat inactive");
        }
        self.heads.update(host, start)?;
        match host.display_probe.take() {
            Some(Probe::Hold) => {
                sources.disable(&self.heads.flips)?;
                host.dirty = true;
                println!("flip dispatch held");
            }
            Some(Probe::Release) => {
                sources.enable(&self.heads.flips)?;
                println!("flip dispatch resumed");
            }
            Some(Probe::Resume) if !host.stop && self.input.is_none() => {
                self.resume(host, sources)?
            }
            Some(Probe::Inspect) => self.heads.inspect(host)?,
            None | Some(Probe::Resume) => {}
        }
        Ok(())
    }
    pub fn gles(&mut self) -> Option<&mut smithay::backend::renderer::gles::GlesRenderer> {
        self.heads.gles()
    }
    pub fn draining(&self) -> bool {
        self.heads.draining()
    }
    pub fn timeout(&self, dirty: bool, stopping: bool) -> Result<Option<Duration>> {
        if self.input.is_none() && !stopping {
            return Ok(None);
        }
        self.heads.timeout(dirty, stopping)
    }
    pub fn draw(&mut self, host: &mut Host) -> Result<()> {
        if !host.active {
            return Ok(());
        }
        self.heads.draw(host)
    }
}

fn transition<T: PartialEq>(held: &mut Vec<T>, code: T, pressed: bool) -> bool {
    match (pressed, held.iter().position(|key| *key == code)) {
        (true, None) => held.push(code),
        (false, Some(index)) => {
            held.swap_remove(index);
        }
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_activation_rejects_orphan_releases_and_duplicate_presses() {
        let mut held = Vec::new();
        assert!(transition(&mut held, 1, true));
        assert!(!transition(&mut held, 1, true));
        assert!(transition(&mut held, 2, true));
        assert!(transition(&mut held, 1, false));
        assert_eq!(held, [2]);
        let mut next = Vec::new();
        assert!(!transition(&mut next, 2, false));
        assert!(transition(&mut next, 2, true));
        assert!(transition(&mut next, 2, false));
        assert!(!transition(&mut next, 2, false));
    }

    #[test]
    fn unauthorized_paths_are_refused_before_open() {
        let mut devices = Devices(vec!["keyboard".into(), "tablet".into()]);
        assert_eq!(
            devices.open_restricted(Path::new("other"), 0).unwrap_err(),
            rustix::io::Errno::ACCESS.raw_os_error()
        );
    }
}
