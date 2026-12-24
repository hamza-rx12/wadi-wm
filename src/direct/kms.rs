//! One dedicated guest controller. No VT, physical device or hotplug support.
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
            Bind, Color32F, Frame, Renderer,
            element::{
                Kind,
                surface::{WaylandSurfaceRenderElement, render_elements_from_surface_tree},
            },
            pixman::PixmanRenderer,
            utils::draw_render_elements,
        },
    },
    reexports::{
        drm::{
            Device,
            control::{Device as Control, Event, connector},
        },
        wayland_server::protocol::wl_surface::WlSurface,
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
    device: DrmDevice,
    next: usize,
    pub mode: smithay::output::Mode,
}

impl AsFd for Scanout {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.device.as_fd()
    }
}

impl Scanout {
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
        let resources = fd.resource_handles()?;
        let [port] = resources.connectors() else {
            return Err("expected exactly one connector".into());
        };
        let output = fd.get_connector(*port, true)?;
        if output.state() != connector::State::Connected {
            return Err("disconnected output".into());
        }
        let encoder = fd.get_encoder(output.current_encoder().ok_or("no active encoder")?)?;
        let crtc = encoder.crtc().ok_or("no active controller")?;
        let mode = output
            .modes()
            .iter()
            .find(|m| m.size() == (800, 600))
            .copied()
            .ok_or("missing lab mode")?;
        let (mut device, _) = DrmDevice::new(fd.clone(), false)?;
        if !device.is_atomic() {
            return Err("atomic KMS required".into());
        }
        let surface = device.create_surface(crtc, mode, &[*port])?;
        let buffers = [
            Buffer::new(&fd, mode.size())?,
            Buffer::new(&fd, mode.size())?,
        ];
        let renderer = PixmanRenderer::new()?;
        eprintln!("direct virtio_gpu {port:?} {crtc:?} {mode:?} Pixman XRGB8888");
        Ok(Self {
            surface,
            renderer,
            buffers,
            device,
            next: 0,
            mode: mode.into(),
        })
    }

    // The caller permits exactly one outstanding flip. Never write the
    // front buffer. A failed submission terminates this lab session.
    pub fn submit(&mut self, root: Option<&WlSurface>) -> Result<()> {
        let size = self.mode.size;
        let full = Rectangle::from_size(size);
        let elements: Vec<WaylandSurfaceRenderElement<PixmanRenderer>> = match root {
            Some(root) => render_elements_from_surface_tree(
                &mut self.renderer,
                root,
                (0, 0),
                1.,
                1.,
                Kind::Unspecified,
            ),
            None => Vec::new(),
        };
        let buffer = &mut self.buffers[self.next];
        {
            let mut fb = self.renderer.bind(&mut buffer.target)?;
            let mut frame = self.renderer.render(&mut fb, size, Transform::Normal)?;
            frame.clear(Color32F::new(0., 0., 0., 1.), &[full])?;
            draw_render_elements(&mut frame, 1., &elements, &[full])?;
            frame.finish()?.wait()?;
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

    pub fn completed(&self) -> Result<bool> {
        let flips = self
            .device
            .receive_events()?
            .filter_map(|event| match event {
                Event::PageFlip(flip) => Some(u32::from(flip.crtc)),
                _ => None,
            });
        matching_flip(self.surface.crtc().into(), flips)
    }
}

fn matching_flip(crtc: u32, mut flips: impl Iterator<Item = u32>) -> Result<bool> {
    match flips.next() {
        None => Ok(false),
        Some(id) if id == crtc && flips.next().is_none() => Ok(true),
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
}
