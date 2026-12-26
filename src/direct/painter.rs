//! Who draws a frame, and into which buffers. A real GPU uses GLES and GBM.
//! Pixman draws on the CPU, for displays without one. Software GLES would
//! only be a slower Pixman, so nothing selects it by itself.
use super::super::Result;
use smithay::{
    backend::{
        allocator::{
            Allocator, Format, Fourcc, Modifier,
            dmabuf::{AsDmabuf, Dmabuf},
            dumb::{DumbAllocator, DumbBuffer},
            gbm::{GbmAllocator, GbmBuffer, GbmBufferFlags, GbmDevice},
        },
        drm::{
            DrmDeviceFd, DrmNode, Framebuffer,
            dumb::{DumbFramebuffer, framebuffer_from_dumb_buffer},
            gbm::{GbmFramebuffer, framebuffer_from_bo},
        },
        egl::EGLDevice,
        renderer::{
            Bind, ImportAll, ImportMem, Renderer,
            gles::GlesRenderer,
            multigpu::{
                ApiDevice, GraphicsApi,
                gbm::{GbmGlesBackend, GbmGlesDevice},
            },
            pixman::PixmanRenderer,
            sync::SyncPoint,
        },
    },
    reexports::drm::control::framebuffer,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Choice {
    /// The GPU if there is one, otherwise Pixman.
    #[default]
    Auto,
    Gles,
    Pixman,
}

impl Choice {
    pub fn parse(arg: &str) -> Option<Self> {
        match arg {
            "--renderer=auto" => Some(Self::Auto),
            "--renderer=gles" => Some(Self::Gles),
            "--renderer=pixman" => Some(Self::Pixman),
            _ => None,
        }
    }
}

/// One frame, drawn the same way by either renderer. The index says which
/// buffer it is, so the caller knows what older frame that buffer holds.
pub trait Paint {
    fn paint<R>(
        self,
        renderer: &mut R,
        fb: &mut R::Framebuffer<'_>,
        buffer: usize,
    ) -> Result<SyncPoint>
    where
        R: Renderer + crate::effects::Effects + ImportAll + ImportMem,
        R::TextureId: Send + Clone + 'static,
        R::Error: 'static;
}

pub enum Painter {
    Pixman(Box<PixmanRenderer>),
    Gles(Box<Gpu>),
}

pub struct Gpu {
    device: GbmGlesDevice<GlesRenderer>,
    allocator: GbmAllocator<DrmDeviceFd>,
}

impl Gpu {
    // Smithay's multi-GPU backend creates the EGL display and context behind
    // a safe interface. Wadi uses its single device directly.
    fn new(fd: &DrmDeviceFd, plane: &[Format]) -> Result<Self> {
        let gbm = GbmDevice::new(fd.clone())?;
        let mut backend = GbmGlesBackend::<GlesRenderer, _>::default();
        backend.add_node(DrmNode::from_file(fd)?, gbm.clone())?;
        let mut devices = Vec::new();
        backend.enumerate(&mut devices)?;
        let device = devices.pop().ok_or("cannot create a GLES context")?;
        let flags = GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT;
        let mut gpu = Self {
            device,
            allocator: GbmAllocator::new(gbm, flags),
        };
        // Find a driver that cannot draw into a display buffer now, while
        // Pixman can still take over.
        let mut trial = gpu.buffer(fd, (64, 64), plane)?;
        drop(gpu.device.renderer_mut().bind(&mut trial.target)?);
        Ok(gpu)
    }

    fn renderer(&self) -> &GlesRenderer {
        self.device.renderer()
    }

    // Only wadi-nested copies pictures for clients.
    #[allow(dead_code)]
    pub fn renderer_mut(&mut self) -> &mut GlesRenderer {
        self.device.renderer_mut()
    }

    fn hardware(&self) -> bool {
        EGLDevice::device_for_display(self.renderer().egl_context().display())
            .is_ok_and(|device| !device.is_software())
    }

    // Use layouts that both the renderer and the plane accept. A plane can
    // still refuse the one the driver picks, so try the simplest one last.
    fn buffer(&mut self, fd: &DrmDeviceFd, (w, h): (u16, u16), plane: &[Format]) -> Result<Buffer> {
        let code = Fourcc::Xrgb8888;
        let modifiers: Vec<Modifier> = self
            .renderer()
            .egl_context()
            .dmabuf_render_formats()
            .iter()
            .filter(|f| f.code == code && plane.contains(f))
            .map(|f| f.modifier)
            .collect();
        if modifiers.is_empty() {
            return Err("the GPU and the display share no buffer format".into());
        }
        let mut attach = |modifiers: &[Modifier]| -> Result<Buffer> {
            let storage = self
                .allocator
                .create_buffer(w.into(), h.into(), code, modifiers)?;
            Ok(Buffer {
                fb: Attached::Gbm(framebuffer_from_bo(fd, &storage, true)?),
                target: storage.export()?,
                _storage: Storage::Gbm(storage),
            })
        };
        attach(&modifiers).or_else(|error| {
            if !modifiers.contains(&Modifier::Linear) {
                return Err(error);
            }
            eprintln!("using a linear display buffer ({error})");
            attach(&[Modifier::Linear])
        })
    }
}

impl Painter {
    pub fn new(fd: &DrmDeviceFd, choice: Choice, plane: &[Format]) -> Result<Self> {
        let reason = match choice {
            Choice::Pixman => "requested".into(),
            Choice::Gles => return Ok(Self::Gles(Box::new(Gpu::new(fd, plane)?))),
            Choice::Auto => match Gpu::new(fd, plane) {
                Ok(gpu) if gpu.hardware() => return Ok(Self::Gles(Box::new(gpu))),
                Ok(_) => "GLES would run on the CPU".into(),
                Err(error) => format!("no usable GPU, {error}"),
            },
        };
        eprintln!("direct renderer pixman ({reason})");
        Ok(Self::Pixman(Box::new(PixmanRenderer::new()?)))
    }

    pub fn name(&self) -> &'static str {
        match self {
            Self::Pixman(_) => "Pixman",
            Self::Gles(gpu) if gpu.hardware() => "GLES",
            Self::Gles(_) => "software GLES",
        }
    }

    // Only wadi-nested shares GPU buffers with clients.
    #[allow(dead_code)]
    pub fn gles(&mut self) -> Option<&mut GlesRenderer> {
        match self {
            Self::Pixman(_) => None,
            Self::Gles(gpu) => Some(gpu.device.renderer_mut()),
        }
    }

    pub fn buffer(
        &mut self,
        fd: &DrmDeviceFd,
        size: (u16, u16),
        plane: &[Format],
    ) -> Result<Buffer> {
        match self {
            Self::Pixman(_) => Buffer::dumb(fd, size),
            Self::Gles(gpu) => gpu.buffer(fd, size, plane),
        }
    }

    pub fn paint(
        &mut self,
        buffer: &mut Buffer,
        index: usize,
        paint: impl Paint,
    ) -> Result<SyncPoint> {
        match self {
            Self::Pixman(renderer) => {
                let mut fb = renderer.bind(&mut buffer.target)?;
                paint.paint(&mut **renderer, &mut fb, index)
            }
            Self::Gles(gpu) => {
                let renderer = gpu.device.renderer_mut();
                let mut fb = renderer.bind(&mut buffer.target)?;
                paint.paint(renderer, &mut fb, index)
            }
        }
    }
}

enum Attached {
    Dumb(DumbFramebuffer),
    Gbm(GbmFramebuffer),
}

enum Storage {
    Dumb(#[allow(dead_code)] DumbBuffer),
    Gbm(#[allow(dead_code)] GbmBuffer),
}

/// Memory the display scans out. Fields drop in order, framebuffer first.
pub struct Buffer {
    fb: Attached,
    target: Dmabuf,
    _storage: Storage,
}

impl Buffer {
    fn dumb(fd: &DrmDeviceFd, (w, h): (u16, u16)) -> Result<Self> {
        let storage = DumbAllocator::new(fd.clone()).create_buffer(
            w.into(),
            h.into(),
            Fourcc::Xrgb8888,
            &[Modifier::Linear],
        )?;
        Ok(Self {
            fb: Attached::Dumb(framebuffer_from_dumb_buffer(fd, &storage, false)?),
            target: storage.export()?,
            _storage: Storage::Dumb(storage),
        })
    }

    pub fn framebuffer(&self) -> framebuffer::Handle {
        match &self.fb {
            Attached::Dumb(fb) => *fb.as_ref(),
            Attached::Gbm(fb) => *fb.as_ref(),
        }
    }

    pub fn format(&self) -> Format {
        match &self.fb {
            Attached::Dumb(fb) => fb.format(),
            Attached::Gbm(fb) => fb.format(),
        }
    }
}
