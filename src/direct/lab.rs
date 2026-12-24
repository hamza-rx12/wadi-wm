//! Dedicated H02 guest. The serial service owns activation, independently of policy.
use super::{Host, Result, kms::Scanout, render::Bounds};
use smithay::{
    backend::{
        input::{AbsolutePositionEvent, Event, InputEvent},
        libinput::LibinputInputBackend,
    },
    reexports::{
        calloop::{Interest, LoopHandle, Mode, PostAction, RegistrationToken, generic::Generic},
        input::{Libinput, LibinputInterface},
        wayland_server::{Resource, protocol::wl_callback::WlCallback},
    },
    utils::Transform,
    wayland::compositor::{SurfaceAttributes, TraversalAction, with_surface_tree_downward},
};
use std::{
    fs, io,
    os::fd::{AsFd, OwnedFd},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

struct Devices([PathBuf; 2]);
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

fn devices() -> Result<[PathBuf; 2]> {
    let mut pair = [None, None];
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
            _ => return Err("unexpected virtual input device".into()),
        };
        if pair[index]
            .replace(Path::new("/dev/input").join(name))
            .is_some()
        {
            return Err("ambiguous virtual input".into());
        }
    }
    let [Some(keyboard), Some(pointer)] = pair else {
        return Err("missing virtual keyboard or tablet".into());
    };
    Ok([keyboard, pointer])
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

pub(super) struct Lab {
    kms: Scanout,
    input: Option<RegistrationToken>,
    pending: Option<(Instant, Vec<WlCallback>)>,
}
impl Lab {
    pub fn new(sources: &LoopHandle<'_, Host>) -> Result<Self> {
        let kms = Scanout::acquire()?;
        sources.insert_source(
            Generic::new(
                kms.as_fd().try_clone_to_owned()?,
                Interest::READ,
                Mode::Level,
            ),
            |_, _, host| {
                host.flip_ready = true;
                Ok(PostAction::Continue)
            },
        )?;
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
                        b'r' => host.activate(true),
                        b'q' => host.stop = true,
                        _ => return Err(io::Error::other("invalid guest control")),
                    },
                }
                Ok(PostAction::Continue)
            },
        )?;
        Ok(Self {
            kms,
            input: None,
            pending: None,
        })
    }
    pub fn start(&mut self, host: &mut Host, sources: &LoopHandle<'_, Host>) -> Result<()> {
        host.outputs.kms_refresh = Some(self.kms.mode.refresh);
        host.resize(self.kms.mode.size);
        host.activate(true);
        self.update(host, sources, Instant::now())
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
            println!("seat inactive");
        }
        if host.active && self.input.is_none() {
            self.input = Some(connect(sources)?);
            println!("seat active");
        }
        if std::mem::take(&mut host.flip_ready) && self.kms.completed()? {
            let (_, callbacks) = self.pending.take().ok_or("unsolicited flip")?;
            for callback in callbacks {
                if callback.is_alive() {
                    callback.done(start.elapsed().as_millis() as u32);
                }
            }
        }
        Ok(())
    }
    pub fn draining(&self) -> bool {
        self.pending.is_some()
    }
    pub fn timeout(&self, dirty: bool) -> Result<Option<Duration>> {
        match &self.pending {
            Some((sent, _)) => Ok(Some(
                Duration::from_secs(3)
                    .checked_sub(sent.elapsed())
                    .ok_or("flip timeout")?,
            )),
            None => Ok(dirty.then_some(Duration::ZERO)),
        }
    }
    pub fn draw(&mut self, host: &mut Host) -> Result<()> {
        if self.pending.is_some() || !std::mem::take(&mut host.dirty) {
            return Ok(());
        }
        let full = Bounds::from_size(self.kms.mode.size);
        let (layers, _) = host.scene(full);
        self.kms.submit_with(|renderer, fb| {
            host.paint(renderer, fb, &layers, full, full, Transform::Normal)?
                .wait()?;
            Ok(())
        })?;
        host.scratch = std::mem::replace(&mut host.presented, layers);
        let mut callbacks = Vec::new();
        host.presented_roots(|root, _| {
            with_surface_tree_downward(
                root,
                (),
                |_, _, _| TraversalAction::DoChildren(()),
                |_, states, _| {
                    callbacks.append(
                        &mut states
                            .cached_state
                            .get::<SurfaceAttributes>()
                            .current()
                            .frame_callbacks,
                    );
                },
                |_, _, _| true,
            );
        });
        self.pending = Some((Instant::now(), callbacks));
        host.refresh_pointer();
        Ok(())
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
        let mut devices = Devices(["keyboard".into(), "tablet".into()]);
        assert_eq!(
            devices.open_restricted(Path::new("other"), 0).unwrap_err(),
            rustix::io::Errno::ACCESS.raw_os_error()
        );
    }
}
