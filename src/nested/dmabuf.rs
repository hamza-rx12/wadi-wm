//! Buffers that clients drew on the GPU, shared without a copy. The renderer
//! belongs to the backend, so requests wait here until it can test them.
//! That happens in the same wake, before anything draws.
use super::{Host, Result};
use smithay::{
    backend::{
        allocator::dmabuf::Dmabuf,
        egl::EGLDevice,
        renderer::{ImportDma, gles::GlesRenderer},
    },
    delegate_dmabuf,
    wayland::dmabuf::{
        DmabufFeedbackBuilder, DmabufGlobal, DmabufHandler, DmabufState, ImportNotifier,
    },
};
use std::os::unix::fs::MetadataExt;

pub(super) struct Buffers {
    state: DmabufState,
    offered: Option<DmabufGlobal>,
    waiting: Vec<(Dmabuf, ImportNotifier)>,
}

impl Buffers {
    pub fn new() -> Self {
        Self {
            state: DmabufState::new(),
            offered: None,
            waiting: Vec::new(),
        }
    }
}

impl Host {
    /// Without a render node clients have no GPU to share, so offer nothing.
    /// They keep using shared memory.
    pub(super) fn offer_dmabuf(&mut self, renderer: &GlesRenderer) -> Result<()> {
        let display = renderer.egl_context().display();
        let Some(path) = EGLDevice::device_for_display(display)
            .ok()
            .filter(|device| !device.is_software())
            .and_then(|device| device.render_device_path().ok())
        else {
            return Ok(());
        };
        let device = std::fs::metadata(path)?.rdev();
        let feedback = DmabufFeedbackBuilder::new(device, renderer.dmabuf_formats()).build()?;
        self.buffers.offered = Some(
            self.buffers
                .state
                .create_global_with_default_feedback::<Host>(&self.handle, &feedback),
        );
        Ok(())
    }

    /// A buffer the renderer refuses is the problem of its client alone.
    pub(super) fn import_dmabufs(&mut self, renderer: &mut GlesRenderer) {
        for (buffer, notifier) in self.buffers.waiting.drain(..) {
            match renderer.import_dmabuf(&buffer, None) {
                // The client may already be gone.
                Ok(_) => drop(notifier.successful::<Host>()),
                Err(_) => notifier.failed(),
            }
        }
    }

    pub(super) fn dmabufs_waiting(&self) -> bool {
        !self.buffers.waiting.is_empty()
    }
}

impl DmabufHandler for Host {
    fn dmabuf_state(&mut self) -> &mut DmabufState {
        &mut self.buffers.state
    }
    fn dmabuf_imported(&mut self, _: &DmabufGlobal, buffer: Dmabuf, notifier: ImportNotifier) {
        self.buffers.waiting.push((buffer, notifier));
    }
}
delegate_dmabuf!(Host);
