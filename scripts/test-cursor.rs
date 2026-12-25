//! Cursor images requested by the fixture client on a private display.
use super::{Client, buffer};
use std::error::Error;
use wayland_client::{
    QueueHandle, delegate_noop,
    globals::GlobalList,
    protocol::{wl_pointer::WlPointer, wl_surface::WlSurface},
};
use wayland_protocols::wp::cursor_shape::v1::client::{
    wp_cursor_shape_device_v1::{Shape, WpCursorShapeDeviceV1 as Device},
    wp_cursor_shape_manager_v1::WpCursorShapeManagerV1 as Manager,
};

delegate_noop!(Client:Manager);
delegate_noop!(Client:Device);

pub(super) struct Cursor {
    pointer: WlPointer,
    shapes: Device,
    surface: Option<WlSurface>,
    /// Serial of the latest wl_pointer.enter, as set_cursor requires.
    pub entered: u32,
}

impl Cursor {
    pub fn new(globals: &GlobalList, pointer: WlPointer, qh: &QueueHandle<Client>) -> Option<Self> {
        let manager: Manager = globals.bind(qh, 1..=1, ()).ok()?;
        Some(Self {
            shapes: manager.get_pointer(&pointer, qh, ()),
            pointer,
            surface: None,
            entered: 0,
        })
    }
}

impl Client {
    pub(super) fn cursor(
        &mut self,
        command: &str,
        qh: &QueueHandle<Self>,
    ) -> Result<(), Box<dyn Error>> {
        let cursor = self.input.cursor.as_mut().ok_or("missing cursor shapes")?;
        match command {
            "cursor-hide" => cursor.pointer.set_cursor(cursor.entered, None, 0, 0),
            "cursor-text" => cursor.shapes.set_shape(cursor.entered, Shape::Text),
            "cursor-shift" => {
                // Attach offsets move the image and leave the pointer alone.
                let surface = cursor.surface.as_ref().ok_or("missing cursor surface")?;
                buffer::paint_at(&self.shm, surface, (20, 20), (-10, 0), 0xf01414, qh);
            }
            "cursor-empty" => {
                // A surface without a buffer is a valid way to hide it.
                let surface = self.compositor.create_surface(qh, ());
                cursor
                    .pointer
                    .set_cursor(cursor.entered, Some(&surface), 0, 0);
                cursor.surface = Some(surface);
            }
            "cursor-dense" => {
                // 256 buffer pixels per unit overflow Pixman's fixed point.
                let surface = self.compositor.create_surface(qh, ());
                cursor
                    .pointer
                    .set_cursor(cursor.entered, Some(&surface), 0, 0);
                surface.set_buffer_scale(256);
                buffer::paint(&self.shm, &surface, 1280, 1280, 0xf01414, qh);
            }
            _ => {
                let surface = cursor
                    .surface
                    .get_or_insert_with(|| self.compositor.create_surface(qh, ()));
                cursor
                    .pointer
                    .set_cursor(cursor.entered, Some(surface), 5, 7);
                let color = if command == "cursor-red" {
                    0xf01414
                } else {
                    0x14f014
                };
                // Animated cursors wait for this before the next image.
                surface.frame(qh, ());
                buffer::paint(&self.shm, surface, 20, 20, color, qh);
            }
        }
        println!("{command}");
        Ok(())
    }
}
