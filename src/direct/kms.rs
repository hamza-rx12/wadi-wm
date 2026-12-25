//! One guarded guest DRM master, one surface and buffer pair per active CRTC.
use super::Result;
use smithay::{
    backend::{
        allocator::{
            Allocator, Fourcc, Modifier,
            dmabuf::{AsDmabuf, Dmabuf},
            dumb::{DumbAllocator, DumbBuffer},
        },
        drm::{
            DrmDevice, DrmDeviceFd, DrmSurface, PlaneConfig, PlaneState,
            dumb::{DumbFramebuffer, framebuffer_from_dumb_buffer},
        },
        renderer::{
            Bind,
            pixman::{PixmanRenderer, PixmanTarget},
        },
    },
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

struct Buffer {
    fb: DumbFramebuffer,
    target: Dmabuf,
    _storage: DumbBuffer,
}

impl Buffer {
    fn new(fd: &DrmDeviceFd, (w, h): (u16, u16)) -> Result<Self> {
        let storage = DumbAllocator::new(fd.clone()).create_buffer(
            w.into(),
            h.into(),
            Fourcc::Xrgb8888,
            &[Modifier::Linear],
        )?;
        Ok(Self {
            fb: framebuffer_from_dumb_buffer(fd, &storage, false)?,
            target: storage.export()?,
            _storage: storage,
        })
    }
}

pub(super) struct Scanout {
    surface: DrmSurface,
    renderer: PixmanRenderer,
    buffers: [Buffer; 2],
    next: usize,
    pub mode: smithay::output::Mode,
}

pub(super) struct Card(DrmDevice);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Route {
    pub port: usize,
    pub crtc: crtc::Handle,
    connector: connector::Handle,
    mode: Mode,
}

impl AsFd for Card {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}

impl Card {
    pub fn acquire() -> Result<Self> {
        // Fail before opening a device outside the dedicated H00 guest.
        if !fs::read_to_string("/proc/cmdline")?
            .split_whitespace()
            .any(|s| s == "wadi.lab=1")
            || fs::read_to_string("/sys/class/dmi/id/sys_vendor")?.trim() != "QEMU"
            || !fs::canonicalize("/sys/class/drm/card0/device/driver")?.ends_with("virtio-pci")
        {
            return Err("requires the private QEMU virtio-gpu lab".into());
        }
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open("/dev/dri/card0")?;
        let fd = DrmDeviceFd::new(DeviceFd::from(OwnedFd::from(file)));
        if fd.get_driver()?.name() != "virtio_gpu" {
            return Err("unexpected DRM driver".into());
        }
        fd.acquire_master_lock()?;
        let (device, _) = DrmDevice::new(fd, false)?;
        if !device.is_atomic() {
            return Err("atomic KMS required".into());
        }
        Ok(Self(device))
    }

    // virtio_gpu assigns a dedicated encoder and controller to each connector.
    // A newly plugged connector need not have a current encoder yet.
    pub fn routes(&self, limit: usize) -> Result<[Option<Route>; 2]> {
        let fd = self.0.device_fd();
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
        let surface = self.0.create_surface(crtc, mode, &[connector])?;
        let fd = self.0.device_fd();
        let buffers = [Buffer::new(fd, mode.size())?, Buffer::new(fd, mode.size())?];
        let renderer = PixmanRenderer::new()?;
        eprintln!("direct virtio_gpu {connector:?} {crtc:?} {mode:?} Pixman XRGB8888");
        Ok(Scanout {
            surface,
            renderer,
            buffers,
            next: 0,
            mode: mode.into(),
        })
    }

    pub fn flips(&self) -> Result<impl Iterator<Item = crtc::Handle>> {
        Ok(self.0.receive_events()?.filter_map(|event| match event {
            Event::PageFlip(flip) => Some(flip.crtc),
            _ => None,
        }))
    }
}

impl Scanout {
    // The index tells the caller which older frame the buffer still holds.
    // The caller permits exactly one outstanding flip. Never write the
    // front buffer. A failed submission terminates this lab session.
    pub fn submit_with(
        &mut self,
        paint: impl FnOnce(&mut PixmanRenderer, &mut PixmanTarget<'_>, usize) -> Result<()>,
    ) -> Result<()> {
        let size = self.mode.size;
        let full = Rectangle::from_size(size);
        let buffer = &mut self.buffers[self.next];
        {
            let mut fb = self.renderer.bind(&mut buffer.target)?;
            paint(&mut self.renderer, &mut fb, self.next)?;
        }
        let plane = PlaneState {
            handle: self.surface.plane(),
            config: Some(PlaneConfig {
                src: Rectangle::from_size((f64::from(size.w), f64::from(size.h)).into()),
                dst: full,
                transform: Transform::Normal,
                alpha: 1.,
                damage_clips: None,
                fb: *buffer.fb.as_ref(),
                fence: None,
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
