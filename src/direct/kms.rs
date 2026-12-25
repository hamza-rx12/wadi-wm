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
        control::{Device as Control, Event, Mode, ModeTypeFlags, connector, crtc},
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
    /// The guest, with its fixed ports. Otherwise a real console.
    lab: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Route {
    pub port: usize,
    /// Built into the computer, under its lid.
    pub panel: bool,
    pub crtc: crtc::Handle,
    connector: connector::Handle,
    kind: connector::Interface,
    number: u32,
    mode: Mode,
}

#[allow(dead_code)]
impl Route {
    /// The kernel's name for the connector, such as eDP-1.
    pub fn name(&self) -> String {
        format!("{}-{}", self.kind.as_str(), self.number)
    }

    pub fn mode(&self) -> smithay::output::Mode {
        self.mode.into()
    }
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
    pub fn acquire(choice: Choice, lent: Option<OwnedFd>, lab: bool) -> Result<Self> {
        if lab {
            Self::guard()?;
        } else if lent.is_none() {
            return Err("a console needs a seat manager".into());
        }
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
        if lab && fd.get_driver()?.name() != "virtio_gpu" {
            return Err("unexpected DRM driver".into());
        }
        // A seat manager hands over a device that already controls the display.
        if direct {
            fd.acquire_master_lock()?;
        }
        // Another desktop can leave planes and controllers in use that Wadi never
        // touches. Start from a cleared state, as after each console switch.
        let (device, _) = DrmDevice::new(fd, !lab)?;
        if !device.is_atomic() {
            return Err("atomic KMS required".into());
        }
        let mut formats = Vec::new();
        if let Some(crtc) = device.crtcs().first() {
            for plane in device.planes(crtc)?.primary {
                formats.extend(plane.formats.iter().copied());
            }
        }
        let painter = Painter::new(device.device_fd(), choice, &formats)?;
        Ok(Self {
            painter,
            device,
            lab,
        })
    }

    #[allow(dead_code)]
    pub fn lab(&self) -> bool {
        self.lab
    }

    /// The displays of a real computer, at most two. Those in use keep their
    /// slot and their controller. A controller that still drains is taken.
    #[allow(dead_code)]
    pub fn displays(
        &self,
        used: [Option<Route>; 2],
        draining: &[crtc::Handle],
        shut: bool,
    ) -> Result<[Option<Route>; 2]> {
        let fd = self.device.device_fd();
        let resources = fd.resource_handles()?;
        let mut found = Vec::new();
        for &connector in resources.connectors() {
            // A display chain can change while it is read. Do not lose a
            // display in use over one failed question.
            let Ok(info) = fd.get_connector(connector, true) else {
                let old = used.iter().flatten().find(|r| r.connector == connector);
                found.extend(old.map(Found::kept));
                continue;
            };
            if info.state() != connector::State::Connected
                || info.interface() == connector::Interface::Writeback
            {
                continue;
            }
            let preferred = |m: &&Mode| m.mode_type().contains(ModeTypeFlags::PREFERRED);
            let modes = info.modes();
            let Some(mode) = modes.iter().find(preferred).or(modes.first()) else {
                continue;
            };
            let mut crtcs = Vec::new();
            for &encoder in info.encoders() {
                if let Ok(encoder) = fd.get_encoder(encoder) {
                    crtcs.extend(resources.filter_crtcs(encoder.possible_crtcs()));
                }
            }
            found.push(Found {
                panel: self.panel(&info),
                connector,
                kind: info.interface(),
                number: info.interface_id(),
                mode: *mode,
                crtcs,
            });
        }
        Ok(assign(found, used, draining, shut))
    }

    fn panel(&self, info: &connector::Info) -> bool {
        use connector::Interface::{DSI, EmbeddedDisplayPort, LVDS, Virtual};
        match info.interface() {
            EmbeddedDisplayPort | LVDS | DSI => true,
            // All ports of a guest are virtual, and the first one plays the panel.
            Virtual => info.interface_id() == 1,
            _ => false,
        }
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
            let panel = self.panel(&output);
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
                    kind: output.interface(),
                    number: output.interface_id(),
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
            "direct {} {connector:?} {crtc:?} {mode:?} {} {:?}",
            if self.lab { "virtio_gpu" } else { "display" },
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

struct Found {
    panel: bool,
    connector: connector::Handle,
    kind: connector::Interface,
    number: u32,
    mode: Mode,
    crtcs: Vec<crtc::Handle>,
}

impl Found {
    fn kept(route: &Route) -> Self {
        Self {
            panel: route.panel,
            connector: route.connector,
            kind: route.kind,
            number: route.number,
            mode: route.mode,
            crtcs: vec![route.crtc],
        }
    }
}

fn assign(
    mut found: Vec<Found>,
    used: [Option<Route>; 2],
    draining: &[crtc::Handle],
    shut: bool,
) -> [Option<Route>; 2] {
    if shut && found.iter().any(|f| !f.panel) {
        found.retain(|f| !f.panel);
    }
    let mut routes = used.map(|old| {
        let old = old?;
        let same = |f: &Found| f.connector == old.connector && f.mode == old.mode;
        let at = found.iter().position(same)?;
        found.remove(at);
        Some(old)
    });
    // The panel first, then in the order of the kernel.
    found.sort_by_key(|f| !f.panel);
    for f in found {
        let taken: Vec<_> = routes.iter().flatten().map(|r| r.crtc).collect();
        let free = |c: &crtc::Handle| !taken.contains(c) && !draining.contains(c);
        let Some(port) = routes.iter().position(Option::is_none) else {
            break;
        };
        let Some(crtc) = f.crtcs.into_iter().find(free) else {
            continue;
        };
        routes[port] = Some(Route {
            port,
            panel: f.panel,
            crtc,
            connector: f.connector,
            kind: f.kind,
            number: f.number,
            mode: f.mode,
        });
    }
    routes
}

/// The kernel refused, usually because another program controls the display
/// now. A failed test hides its reason. Without a seat change it ends Wadi too.
#[allow(dead_code)]
pub(super) fn refused(error: &(dyn std::error::Error + 'static)) -> bool {
    use smithay::backend::drm::DrmError;
    match error.downcast_ref::<DrmError>() {
        Some(DrmError::DeviceInactive | DrmError::TestFailed(_)) => true,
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
        let crtc = smithay::reexports::drm::control::from_u32(1).unwrap();
        assert!(refused(&DrmError::TestFailed(crtc)));
        assert!(!refused(&DrmError::DrmMasterFailed));
        assert!(!refused(&std::io::Error::other("page flip timeout")));
    }

    fn crtc(id: u32) -> crtc::Handle {
        smithay::reexports::drm::control::from_u32(id).unwrap()
    }

    fn found(id: u32, panel: bool, crtcs: &[u32]) -> Found {
        use smithay::reexports::drm::control::from_u32;
        Found {
            panel,
            connector: from_u32(id).unwrap(),
            kind: connector::Interface::DisplayPort,
            number: id,
            mode: drm_ffi::drm_mode_modeinfo::default().into(),
            crtcs: crtcs.iter().map(|id| crtc(*id)).collect(),
        }
    }

    fn ids(routes: &[Option<Route>; 2]) -> [Option<(u32, u32)>; 2] {
        routes.map(|r| r.map(|r| (r.number, r.crtc.into())))
    }

    #[test]
    fn displays_keep_their_slot_and_never_share_a_controller() {
        let all = [1, 2, 3];
        let none = [None, None];
        let both = || vec![found(20, false, &all), found(10, true, &all)];
        // The panel comes first, whatever the kernel lists first.
        let two = assign(both(), none, &[], false);
        assert_eq!(ids(&two), [Some((10, 1)), Some((20, 2))]);
        // A third display waits, and the others stay as they are.
        let three = || {
            let mut list = both();
            list.insert(0, found(30, false, &all));
            list
        };
        assert_eq!(assign(three(), two, &[], false), two);
        // It takes the free slot once one leaves, but not a draining controller.
        let mut left = three();
        left.retain(|f| f.number != 10);
        let next = assign(left, two, &[crtc(1)], false);
        assert_eq!(ids(&next), [Some((30, 3)), Some((20, 2))]);
        // A closed panel makes room for another display, unless it is alone.
        let shut = assign(three(), two, &[], true);
        assert_eq!(ids(&shut), [Some((30, 1)), Some((20, 2))]);
        let alone = assign(vec![found(10, true, &all)], none, &[], true);
        assert_eq!(ids(&alone), [Some((10, 1)), None]);
        // Without a free controller a display stays dark.
        let tight = vec![found(1, false, &[1]), found(2, false, &[1])];
        assert_eq!(ids(&assign(tight, none, &[], false)), [Some((1, 1)), None]);
    }
}
