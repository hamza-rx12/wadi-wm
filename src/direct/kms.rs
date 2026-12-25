//! One guarded guest DRM master, one surface and buffer pair per active CRTC.
use super::Result;
#[path = "painter.rs"]
mod painter;
use painter::Buffer;
pub(super) use painter::{Choice, Paint, Painter};
use smithay::{
    backend::drm::{DrmDevice, DrmDeviceFd, DrmSurface, PlaneConfig, PlaneState},
    reexports::drm::{
        Device,
        control::{Device as Control, Event, Mode, connector, crtc},
    },
    utils::{DeviceFd, Rectangle, Transform},
};
use std::{
    fs,
    os::fd::{AsFd, BorrowedFd, OwnedFd},
};

pub(super) const DEVICE: &str = "/dev/dri/card0";

pub(super) struct Scanout {
    surface: DrmSurface,
    buffers: [Buffer; 2],
    next: usize,
    pub mode: smithay::output::Mode,
}

// Every head shares one renderer, and with it the client textures.
pub(super) struct Card {
    pub painter: Painter,
    device: DrmDevice,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Route {
    pub port: usize,
    /// Built into the computer, under its lid.
    pub panel: bool,
    pub crtc: crtc::Handle,
    connector: connector::Handle,
    mode: Mode,
}

impl AsFd for Card {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.device.as_fd()
    }
}

impl Card {
    /// Fail before opening any device outside the dedicated H00 guest.
    pub fn guard() -> Result<()> {
        if !fs::read_to_string("/proc/cmdline")?
            .split_whitespace()
            .any(|s| s == "wadi.lab=1")
            || fs::read_to_string("/sys/class/dmi/id/sys_vendor")?.trim() != "QEMU"
            || !fs::canonicalize("/sys/class/drm/card0/device/driver")?.ends_with("virtio-pci")
        {
            return Err("requires the private QEMU virtio-gpu lab".into());
        }
        Ok(())
    }

    /// Use the display a seat manager lent, or open it as root.
    pub fn acquire(choice: Choice, lent: Option<OwnedFd>) -> Result<Self> {
        Self::guard()?;
        let direct = lent.is_none();
        let file = match lent {
            Some(fd) => fd,
            None => fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(DEVICE)?
                .into(),
        };
        let fd = DrmDeviceFd::new(DeviceFd::from(file));
        if fd.get_driver()?.name() != "virtio_gpu" {
            return Err("unexpected DRM driver".into());
        }
        // A seat manager hands over a device that already controls the display.
        if direct {
            fd.acquire_master_lock()?;
        }
        let (device, _) = DrmDevice::new(fd, false)?;
        if !device.is_atomic() {
            return Err("atomic KMS required".into());
        }
        let painter = Painter::new(device.device_fd(), choice)?;
        Ok(Self { painter, device })
    }

    // virtio_gpu assigns a dedicated encoder and controller to each connector.
    // A newly plugged connector need not have a current encoder yet.
    pub fn routes(&self, limit: usize) -> Result<[Option<Route>; 2]> {
        let fd = self.device.device_fd();
        let resources = fd.resource_handles()?;
        let mut routes = [None; 2];
        if !(1..=limit).contains(&resources.connectors().len()) {
            return Err("unexpected guest connector count".into());
        }
        for &connector in resources.connectors() {
            let output = fd.get_connector(connector, true)?;
            if output.state() != connector::State::Connected {
                continue;
            }
            let port = match output.interface_id() {
                1 => 0,
                2 if limit == 2 => 1,
                _ => return Err("unexpected virtual port".into()),
            };
            // All ports of the guest are virtual, and the first one plays the panel.
            use connector::Interface::{DSI, EmbeddedDisplayPort, LVDS, Virtual};
            let panel = match output.interface() {
                EmbeddedDisplayPort | LVDS | DSI => true,
                Virtual => port == 0,
                _ => false,
            };
            let [encoder] = output.encoders() else {
                return Err("expected dedicated encoder".into());
            };
            let controllers = resources.filter_crtcs(fd.get_encoder(*encoder)?.possible_crtcs());
            let &[crtc] = controllers.as_slice() else {
                return Err("expected dedicated controller".into());
            };
            let mode = output
                .modes()
                .iter()
                .find(|m| m.size() == (800, 600))
                .copied()
                .ok_or("missing lab mode")?;
            if routes[port]
                .replace(Route {
                    port,
                    panel,
                    crtc,
                    connector,
                    mode,
                })
                .is_some()
            {
                return Err("duplicate virtual port".into());
            }
        }
        if let [Some(a), Some(b)] = routes
            && a.crtc == b.crtc
        {
            return Err("shared virtual controller".into());
        }
        Ok(routes)
    }

    pub fn start(&mut self, route: Route) -> Result<Scanout> {
        let Route {
            connector,
            crtc,
            mode,
            ..
        } = route;
        let surface = self.device.create_surface(crtc, mode, &[connector])?;
        let fd = self.device.device_fd().clone();
        let formats: Vec<_> = surface.plane_info().formats.iter().copied().collect();
        let mut buffer = || self.painter.buffer(&fd, mode.size(), &formats);
        let buffers = [buffer()?, buffer()?];
        eprintln!(
            "direct virtio_gpu {connector:?} {crtc:?} {mode:?} {} {:?}",
            self.painter.name(),
            buffers[0].format()
        );
        Ok(Scanout {
            surface,
            buffers,
            next: 0,
            mode: mode.into(),
        })
    }

    // Only a host with a seat manager loses the display while it runs.
    #[allow(dead_code)]
    pub fn pause(&mut self) {
        self.device.pause();
    }

    /// Another program drew here in between. Start from a dark display and
    /// read its state again, so the next frame sets everything.
    #[allow(dead_code)]
    pub fn resume(&mut self) -> Result<()> {
        Ok(self.device.activate(true)?)
    }

    pub fn flips(&self) -> Result<impl Iterator<Item = crtc::Handle>> {
        Ok(self
            .device
            .receive_events()?
            .filter_map(|event| match event {
                Event::PageFlip(flip) => Some(flip.crtc),
                _ => None,
            }))
    }
}

/// The kernel refused because another program controls the display now.
#[allow(dead_code)]
pub(super) fn refused(error: &(dyn std::error::Error + 'static)) -> bool {
    use smithay::backend::drm::DrmError;
    match error.downcast_ref::<DrmError>() {
        Some(DrmError::DeviceInactive) => true,
        Some(DrmError::Access(access)) => {
            access.source.kind() == std::io::ErrorKind::PermissionDenied
        }
        _ => false,
    }
}

impl Scanout {
    /// Disable the controller, its plane and its connector. The next frame
    /// brings them back. Never call this with a flip outstanding.
    #[allow(dead_code)]
    pub fn clear(&self) -> Result<()> {
        Ok(self.surface.clear()?)
    }

    // The caller permits exactly one outstanding flip. Never write the
    // front buffer. A failed submission terminates this lab session.
    pub fn submit(&mut self, painter: &mut Painter, paint: impl Paint) -> Result<()> {
        let size = self.mode.size;
        let buffer = &mut self.buffers[self.next];
        let sync = painter.paint(buffer, self.next, paint)?;
        // Let the kernel hold the flip until the GPU is done. Waiting here
        // would stop input and every client for that long.
        let fence = sync.export();
        if fence.is_none() {
            sync.wait()?;
        }
        let plane = PlaneState {
            handle: self.surface.plane(),
            config: Some(PlaneConfig {
                src: Rectangle::from_size((f64::from(size.w), f64::from(size.h)).into()),
                dst: Rectangle::from_size(size),
                transform: Transform::Normal,
                alpha: 1.,
                damage_clips: None,
                fb: buffer.framebuffer(),
                fence: fence.as_ref().map(|fd| fd.as_fd()),
            }),
        };
        if self.surface.commit_pending() {
            self.surface.commit([plane], true)?
        } else {
            self.surface.page_flip([plane], true)?
        }
        self.next ^= 1;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smithay::backend::drm::DrmError;

    // Smithay keeps its access error private. The guest's seat profile
    // covers a refusal by the kernel.
    #[test]
    fn only_a_lost_display_counts_as_refused() {
        assert!(refused(&DrmError::DeviceInactive));
        assert!(!refused(&DrmError::DrmMasterFailed));
        assert!(!refused(&std::io::Error::other("page flip timeout")));
    }
}
