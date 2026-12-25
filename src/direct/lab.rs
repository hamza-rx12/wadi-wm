//! Displays and input that Wadi drives itself, in the guest or a real console.
//! In the guest a serial service owns activation, independently of policy.
use super::{Host, Result};
#[path = "heads.rs"]
mod heads;
#[path = "session.rs"]
mod session;
use crate::kms::{Card, Choice, DEVICE};
use heads::Heads;
use smithay::{
    backend::{
        input::{
            AbsolutePositionEvent, Event, InputBackend, InputEvent, Switch, SwitchState,
            SwitchToggleEvent,
        },
        libinput::{LibinputInputBackend, LibinputSessionInterface},
        session::{Session, libseat::LibSeatSession},
        udev::primary_gpu,
    },
    reexports::{
        calloop::{Interest, LoopHandle, Mode, PostAction, RegistrationToken, generic::Generic},
        input::{
            Device, Event as Queued, Libinput, LibinputInterface,
            event::{
                DeviceEvent, EventTrait, SwitchEvent,
                switch::{Switch as Sensor, SwitchState as Position},
            },
        },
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

// A closed lid says so right after this. An open one is silent, also if it was
// opened from another console.
fn added(host: &mut Host, device: Device) {
    if device.switch_has_switch(Sensor::Lid) == Ok(true) {
        host.lid.closed = false;
    }
    host.touchpad.added(device);
}

// A fresh path context per activation closes both event descriptors on
// removal. Never resume an old queue or forward a release without its press.
fn connect(
    host: &mut Host,
    sources: &LoopHandle<'_, Host>,
    session: Option<&LibSeatSession>,
) -> Result<RegistrationToken> {
    // A seat follows its devices as they come and go. The fixed lab devices
    // pause everything instead, so tests can see the loss.
    let seated = session.is_some();
    let mut context = if let Some(session) = session {
        let access = LibinputSessionInterface::from(session.clone());
        let mut context = Libinput::new_with_udev(access);
        context
            .udev_assign_seat(&session.seat())
            .map_err(|()| "libinput rejected the seat")?;
        context
    } else {
        let paths = devices()?;
        let mut context = Libinput::new_from_path(Devices(paths.clone()));
        for path in paths {
            context
                .path_add_device(path.to_str().ok_or("invalid input path")?)
                .ok_or("libinput rejected device")?;
        }
        context
    };
    // The devices found just now wait in a queue that wakes nobody. Without
    // this, a lid that is already closed is noticed with the first key press.
    for event in &mut context {
        match event {
            Queued::Device(DeviceEvent::Added(event)) => added(host, event.device()),
            Queued::Switch(SwitchEvent::Toggle(event)) if event.switch() == Some(Sensor::Lid) => {
                host.lid.closed = event.switch_state() == Position::On;
            }
            _ => {}
        }
    }
    let backend = LibinputInputBackend::new(context);
    let mut keys = Vec::new();
    Ok(sources
        .insert_source(backend, move |event, _, host| {
            match &event {
                InputEvent::DeviceAdded { device } => {
                    added(host, device.clone());
                }
                InputEvent::SwitchToggle { event } => {
                    if SwitchToggleEvent::switch(event) == Some(Switch::Lid) {
                        host.lid_moved(SwitchToggleEvent::state(event) == SwitchState::On);
                    }
                    return;
                }
                InputEvent::DeviceRemoved { device } => {
                    if device.switch_has_switch(Sensor::Lid) == Ok(true) {
                        host.lid.closed = false;
                    }
                    host.touchpad.removed(device);
                }
                _ => host.idle.touched = true,
            }
            if wakes(&event) {
                host.power.wake(&host.outputs.heads);
            }
            if !host.active {
                return;
            }
            match event {
                InputEvent::DeviceRemoved { .. } if !seated => host.activate(false),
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

/// Where Wadi drives the displays itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Place {
    /// The guest, with devices opened as root.
    Guest,
    /// The guest, with devices lent by a seat manager.
    GuestSeat,
    /// A console of a real computer.
    Console,
}

/// Refuse to start where a display already belongs to someone.
fn desktop_free() -> Result<()> {
    if ["WAYLAND_DISPLAY", "WAYLAND_SOCKET", "DISPLAY"]
        .iter()
        .any(|name| std::env::var_os(name).is_some())
    {
        return Err("--tty needs a console of its own, this is inside a desktop".into());
    }
    if rustix::process::geteuid().is_root() {
        return Err("--tty must not run as root".into());
    }
    Ok(())
}

pub(super) struct Lab {
    heads: Heads,
    input: Option<RegistrationToken>,
    session: Option<LibSeatSession>,
}
impl Lab {
    pub fn new(sources: &LoopHandle<'_, Host>, choice: Choice, place: Place) -> Result<Self> {
        if place == Place::Console {
            desktop_free()?;
        } else {
            Card::guard()?;
        }
        let mut session = if place != Place::Guest {
            Some(session::open(sources)?)
        } else {
            None
        };
        let card = match &session {
            Some(session) if place == Place::Console => {
                let seat = session.seat();
                Some(primary_gpu(seat)?.ok_or("this seat has no graphics card")?)
            }
            _ => None,
        };
        let lent = session
            .as_mut()
            .map(|session| session::device(session, card.as_deref().unwrap_or(Path::new(DEVICE))))
            .transpose()?;
        let heads = Heads::new(sources, choice, lent, card.as_deref())?;
        // A real console has no harness, and its input belongs to the shell.
        if place == Place::Console {
            return Ok(Self {
                heads,
                input: None,
                session,
            });
        }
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
        Ok(Self {
            heads,
            input: None,
            session,
        })
    }
    pub fn resume(&mut self, host: &mut Host, sources: &LoopHandle<'_, Host>) -> Result<()> {
        if self.session.is_some() && !self.heads.retake_display()? {
            return Ok(());
        }
        self.heads.resume(host)?;
        self.input = Some(connect(host, sources, self.session.as_ref())?);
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
            host.touchpad.disconnect();
            self.heads.pause(host);
            if self.session.is_some() {
                self.heads.yield_display();
            }
            println!("seat inactive");
        }
        if let Some(session) = &mut self.session {
            if let Some(console) = host.console.take()
                && let Err(error) = session.change_vt(console)
            {
                eprintln!("cannot switch to console {console}: {error}");
            }
            if std::mem::take(&mut host.seat_returned) && !host.stop && self.input.is_none() {
                self.resume(host, sources)?;
            }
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
    pub fn painter(&mut self) -> &mut crate::kms::Painter {
        self.heads.painter()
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

/// Whether input switches dark displays on. A release does not, because it
/// can belong to the very shortcut that switched them off.
fn wakes<B: InputBackend>(event: &InputEvent<B>) -> bool {
    use smithay::backend::input::{ButtonState, KeyState, KeyboardKeyEvent, PointerButtonEvent};
    match event {
        InputEvent::DeviceAdded { .. } | InputEvent::DeviceRemoved { .. } => false,
        InputEvent::Keyboard { event } => event.state() == KeyState::Pressed,
        InputEvent::PointerButton { event } => event.state() == ButtonState::Pressed,
        _ => true,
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
