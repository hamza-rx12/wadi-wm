//! Screenshots through ext-image-copy-capture-v1. A capture repeats the last
//! presented scene into its own image with the painter of the displays, so it
//! can never show what a lock hides. Without a waiting client this costs one
//! empty check per wake.
use super::{Host, Result, outputs::Head, render::Regions};
use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{ExportMem, ImportAll, ImportMem, Offscreen, Renderer},
    },
    reexports::{
        wayland_protocols::ext::{
            image_capture_source::v1::server::{
                ext_image_capture_source_v1::{self as source, ExtImageCaptureSourceV1 as Source},
                ext_output_image_capture_source_manager_v1::{
                    self as outputs, ExtOutputImageCaptureSourceManagerV1 as Outputs,
                },
            },
            image_copy_capture::v1::server::{
                ext_image_copy_capture_cursor_session_v1::{
                    self as pointer, ExtImageCopyCaptureCursorSessionV1 as Pointer,
                },
                ext_image_copy_capture_frame_v1::{
                    self as frame, ExtImageCopyCaptureFrameV1 as Frame, FailureReason,
                },
                ext_image_copy_capture_manager_v1::{
                    self as manager, ExtImageCopyCaptureManagerV1 as Manager, Options,
                },
                ext_image_copy_capture_session_v1::{
                    self as session, ExtImageCopyCaptureSessionV1 as Session,
                },
            },
        },
        wayland_server::{
            Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource, WEnum,
            backend::ClientId,
            protocol::{wl_buffer::WlBuffer, wl_shm::Format},
        },
    },
    utils::{Clock, Monotonic, Rectangle, Size},
    wayland::shm::with_buffer_contents_mut,
};
use std::{sync::Mutex, time::Duration};
use wadi::desktop::OutputId;

/// The output that a source names. None never had one.
type Origin = Option<OutputId>;

struct Stream {
    session: Session,
    head: Origin,
    cursors: bool,
    size: Size<i32, smithay::utils::Physical>,
    /// The picture of the last capture.
    seen: Option<(u64, u64)>,
    frame: Option<Frame>,
}

struct Job {
    frame: Frame,
    buffer: WlBuffer,
    session: Session,
    head: OutputId,
    cursors: bool,
    after: Option<(u64, u64)>,
}

impl Job {
    /// A first capture needs any picture, a later one a different picture.
    fn ready(&self, head: &Head) -> bool {
        let now = head.picture(self.cursors);
        now.is_some() && self.after != now
    }
}

pub(super) struct Captures {
    streams: Vec<Stream>,
    jobs: Vec<Job>,
}

#[derive(Default)]
pub(super) struct Request {
    session: Option<Session>,
    buffer: Option<WlBuffer>,
    sent: bool,
}

/// An event cannot be rendered in the callback that requested it, so jobs wait
/// here until the loop has a renderer at hand.
impl Captures {
    pub fn new(display: &DisplayHandle) -> Self {
        display.create_global::<Host, Outputs, _>(1, ());
        display.create_global::<Host, Manager, _>(1, ());
        Self {
            streams: Vec::new(),
            jobs: Vec::new(),
        }
    }

    pub fn waiting(&self, heads: &[Head]) -> bool {
        self.jobs
            .iter()
            .any(|job| heads.iter().any(|h| h.id == job.head && job.ready(h)))
    }

    /// Outputs changed. Announce new sizes and stop streams without output.
    pub fn relayout(&mut self, heads: &[Head]) {
        let find = |id| heads.iter().find(|h| Some(h.id) == id);
        self.jobs.retain(|job| {
            let keep = find(Some(job.head)).is_some();
            if !keep {
                job.frame.failed(FailureReason::Stopped);
            }
            keep
        });
        self.streams.retain_mut(|stream| {
            let Some(head) = find(stream.head) else {
                stream.session.stopped();
                return false;
            };
            stream.announce(head);
            true
        });
    }

    fn forget(&mut self, frame: &Frame) {
        self.jobs.retain(|job| job.frame != *frame);
        for stream in &mut self.streams {
            if stream.frame.as_ref() == Some(frame) {
                stream.frame = None;
            }
        }
    }
}

impl Stream {
    fn announce(&mut self, head: &Head) {
        let size = head.buffer_size();
        if self.size != size {
            self.size = size;
            self.session.buffer_size(size.w as u32, size.h as u32);
            self.session.shm_format(Format::Xrgb8888);
            self.session.done();
        }
    }
}

impl Host {
    pub(super) fn capture<R, T>(&mut self, renderer: &mut R)
    where
        R: Renderer + crate::effects::Effects + ImportAll + ImportMem + ExportMem + Offscreen<T>,
        R::TextureId: Send + Clone + 'static,
        R::Error: 'static,
    {
        let jobs = std::mem::take(&mut self.captures.jobs);
        for job in jobs {
            let Some(head) = self.outputs.get(job.head) else {
                job.frame.failed(FailureReason::Stopped);
                continue;
            };
            if !job.ready(head) {
                self.captures.jobs.push(job);
                continue;
            }
            let picture = head.picture(job.cursors);
            let transform = head.output.current_transform();
            let size = head.buffer_size();
            if !fits(&job.buffer, size.w, size.h) {
                job.frame.failed(FailureReason::BufferConstraints);
                continue;
            }
            if let Err(error) = self.copy(renderer, head, &job) {
                diagnostic!("wadi-nested: screenshot failed: {error}");
                job.frame.failed(FailureReason::Unknown);
                continue;
            }
            let now: Duration = Clock::<Monotonic>::new().now().into();
            job.frame.transform(transform.into());
            job.frame.damage(0, 0, size.w, size.h);
            job.frame.presentation_time(
                (now.as_secs() >> 32) as u32,
                now.as_secs() as u32,
                now.subsec_nanos(),
            );
            job.frame.ready();
            if let Some(stream) = self
                .captures
                .streams
                .iter_mut()
                .find(|s| s.session == job.session)
            {
                stream.seen = picture;
            }
        }
    }

    fn copy<R, T>(&self, renderer: &mut R, head: &Head, job: &Job) -> Result<()>
    where
        R: Renderer + crate::effects::Effects + ImportAll + ImportMem + ExportMem + Offscreen<T>,
        R::TextureId: Send + Clone + 'static,
        R::Error: 'static,
    {
        let full = head.projection.pixels;
        let size = head.buffer_size();
        let area = Rectangle::from_size((size.w, size.h).into());
        let shots = if job.cursors {
            self.cursor.presented.as_slice()
        } else {
            &[]
        };
        let mut image = renderer.create_buffer(Fourcc::Abgr8888, area.size)?;
        let mut target = renderer.bind(&mut image)?;
        let done = self.paint(
            renderer,
            &mut target,
            (&self.presented, &self.shadows, shots),
            full,
            &Regions::from(full),
            head.output.current_transform(),
        )?;
        done.wait()?;
        let mapping = renderer.copy_framebuffer(&target, area, Fourcc::Argb8888)?;
        // `flipped` tells how GL counts rows. Like a display buffer, this image
        // was painted with its top row first.
        let pixels = renderer.map_texture(&mapping)?;
        write(&job.buffer, pixels, size.w as usize)
    }
}

fn fits(buffer: &WlBuffer, w: i32, h: i32) -> bool {
    smithay::wayland::shm::with_buffer_contents(buffer, |_, _, data| {
        (data.width, data.height, data.format) == (w, h, Format::Xrgb8888)
    })
    .unwrap_or(false)
}

/// The first byte of every row of a buffer inside its pool. None if any row
/// would leave the pool.
fn rows(
    offset: i32,
    stride: i32,
    height: i32,
    bytes: usize,
    pool: usize,
) -> Option<impl Iterator<Item = usize>> {
    let (offset, stride) = (usize::try_from(offset).ok()?, usize::try_from(stride).ok()?);
    let height = usize::try_from(height).ok()?;
    let end = stride
        .checked_mul(height.checked_sub(1)?)?
        .checked_add(offset)?
        .checked_add(bytes)?;
    (bytes <= stride && end <= pool).then(|| (0..height).map(move |y| offset + y * stride))
}

/// Copy packed rows of four byte pixels into a client's shared memory.
#[expect(
    unsafe_code,
    reason = "Smithay offers client memory only as a raw pointer"
)]
fn write(buffer: &WlBuffer, pixels: &[u8], width: usize) -> Result<()> {
    let bytes = width * 4;
    with_buffer_contents_mut(buffer, |pool, len, data| {
        let starts = rows(data.offset, data.stride, data.height, bytes, len)
            .filter(|_| bytes > 0 && pixels.len() == bytes * data.height as usize)
            .ok_or("the buffer does not fit its pool")?;
        for (y, start) in starts.enumerate() {
            let row = &pixels[y * bytes..(y + 1) * bytes];
            // SAFETY: `pool` is valid for writes of `len` bytes during this
            // callback, and `rows` proved that start + bytes <= len. `row` is
            // our own memory, so the two never overlap. No reference to the
            // client's memory is made, because the client may write to it.
            // If it shrinks the file, Smithay's SIGBUS handler reports an error.
            unsafe { std::ptr::copy_nonoverlapping(row.as_ptr(), pool.add(start), bytes) };
        }
        Ok(())
    })?
}

macro_rules! global {
    ($interface:ty) => {
        impl GlobalDispatch<$interface, ()> for Host {
            fn bind(
                _: &mut Self,
                _: &DisplayHandle,
                _: &Client,
                id: New<$interface>,
                _: &(),
                init: &mut DataInit<'_, Self>,
            ) {
                init.init(id, ());
            }
        }
    };
}
global!(Outputs);
global!(Manager);

impl Dispatch<Outputs, ()> for Host {
    fn request(
        host: &mut Self,
        _: &Client,
        _: &Outputs,
        request: outputs::Request,
        _: &(),
        _: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        if let outputs::Request::CreateSource { source, output } = request {
            let head = host.outputs.heads.iter().find(|h| h.output.owns(&output));
            init.init(source, head.map(|h| h.id));
        }
    }
}

impl Dispatch<Source, Origin> for Host {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &Source,
        _: source::Request,
        _: &Origin,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
    }
}

impl Dispatch<Manager, ()> for Host {
    fn request(
        host: &mut Self,
        _: &Client,
        resource: &Manager,
        request: manager::Request,
        _: &(),
        _: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        match request {
            manager::Request::CreateSession {
                session,
                source,
                options,
            } => {
                let session = init.init(session, ());
                let WEnum::Value(options) = options else {
                    resource.post_error(manager::Error::InvalidOption, "unknown capture option");
                    return;
                };
                let head = source.data::<Origin>().copied().flatten();
                let Some(head) = head.and_then(|id| host.outputs.get(id)) else {
                    session.stopped();
                    return;
                };
                let mut stream = Stream {
                    session,
                    head: Some(head.id),
                    cursors: options.contains(Options::PaintCursors),
                    size: Default::default(),
                    seen: None,
                    frame: None,
                };
                stream.announce(head);
                host.captures.streams.push(stream);
            }
            // Cursor images are not shared. An unused session is valid.
            manager::Request::CreatePointerCursorSession { session, .. } => {
                init.init(session, Mutex::new(false));
            }
            _ => {}
        }
    }
}

impl Dispatch<Pointer, Mutex<bool>> for Host {
    fn request(
        _: &mut Self,
        _: &Client,
        resource: &Pointer,
        request: pointer::Request,
        used: &Mutex<bool>,
        _: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        if let pointer::Request::GetCaptureSession { session } = request {
            let session = init.init(session, ());
            if used
                .lock()
                .map_or(true, |mut used| std::mem::replace(&mut used, true))
            {
                resource.post_error(pointer::Error::DuplicateSession, "session already exists");
            } else {
                session.stopped();
            }
        }
    }
}

impl Dispatch<Session, ()> for Host {
    fn request(
        host: &mut Self,
        _: &Client,
        resource: &Session,
        request: session::Request,
        _: &(),
        _: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        let session::Request::CreateFrame { frame } = request else {
            return;
        };
        let frame = init.init(
            frame,
            Mutex::new(Request {
                session: Some(resource.clone()),
                ..Default::default()
            }),
        );
        let stream = host
            .captures
            .streams
            .iter_mut()
            .find(|s| s.session == *resource);
        if let Some(stream) = stream {
            if stream.frame.is_some() {
                resource.post_error(session::Error::DuplicateFrame, "a frame already exists");
            } else {
                stream.frame = Some(frame);
            }
        }
    }
    fn destroyed(host: &mut Self, _: ClientId, resource: &Session, _: &()) {
        // Frames that are already requested still complete.
        host.captures.streams.retain(|s| s.session != *resource);
    }
}

impl Dispatch<Frame, Mutex<Request>> for Host {
    fn request(
        host: &mut Self,
        _: &Client,
        resource: &Frame,
        request: frame::Request,
        data: &Mutex<Request>,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        let Ok(mut state) = data.lock() else {
            return;
        };
        if matches!(request, frame::Request::Destroy) {
            return;
        }
        if state.sent {
            resource.post_error(frame::Error::AlreadyCaptured, "capture was already sent");
            return;
        }
        match request {
            frame::Request::AttachBuffer { buffer } => state.buffer = Some(buffer),
            frame::Request::DamageBuffer {
                x,
                y,
                width,
                height,
            } => {
                // Every capture writes the whole buffer.
                if x < 0 || y < 0 || width <= 0 || height <= 0 {
                    resource.post_error(frame::Error::InvalidBufferDamage, "invalid damage");
                }
            }
            frame::Request::Capture => {
                let Some(buffer) = state.buffer.take() else {
                    resource.post_error(frame::Error::NoBuffer, "no buffer attached");
                    return;
                };
                state.sent = true;
                let stream = state
                    .session
                    .as_ref()
                    .and_then(|s| host.captures.streams.iter().find(|t| t.session == *s));
                let Some((stream, head)) = stream.and_then(|s| Some((s, s.head?))) else {
                    resource.failed(FailureReason::Stopped);
                    return;
                };
                // Do not let a hopeless capture wait for the next change.
                if !fits(&buffer, stream.size.w, stream.size.h) {
                    resource.failed(FailureReason::BufferConstraints);
                    return;
                }
                let job = Job {
                    frame: resource.clone(),
                    buffer,
                    session: stream.session.clone(),
                    head,
                    cursors: stream.cursors,
                    after: stream.seen,
                };
                host.captures.jobs.push(job);
            }
            _ => {}
        }
    }
    fn destroyed(host: &mut Self, _: ClientId, resource: &Frame, _: &Mutex<Request>) {
        host.captures.forget(resource);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_never_leave_the_pool() {
        let ok = |o, s, h, b, p| rows(o, s, h, b, p).map(|r| r.collect::<Vec<_>>());
        assert_eq!(ok(0, 8, 3, 8, 24), Some(vec![0, 8, 16]));
        assert_eq!(ok(4, 10, 2, 8, 22), Some(vec![4, 14]));
        assert_eq!(ok(4, 10, 2, 8, 21), None, "last row ends outside");
        assert_eq!(ok(0, 7, 1, 8, 99), None, "rows overlap");
        for bad in [(-1, 8, 1), (0, -8, 1), (0, 8, 0), (0, 8, -1)] {
            assert_eq!(ok(bad.0, bad.1, bad.2, 8, 99), None);
        }
        assert_eq!(ok(i32::MAX, i32::MAX, i32::MAX, 8, 4096), None);
    }
}
