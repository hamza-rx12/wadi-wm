//! Tiny, fixed-color buffers for protocol fixtures on the private display.
use std::{io::Write, os::fd::AsFd};
use wayland_client::{
    Dispatch, QueueHandle,
    protocol::{
        wl_buffer::WlBuffer,
        wl_shm::{Format, WlShm},
        wl_shm_pool::WlShmPool,
        wl_surface::WlSurface,
    },
};

pub fn paint<S>(
    shm: &WlShm,
    surface: &WlSurface,
    width: u32,
    height: u32,
    rgb: u32,
    qh: &QueueHandle<S>,
) where
    S: Dispatch<WlShmPool, ()> + Dispatch<WlBuffer, ()> + 'static,
{
    assert!((1..=4096).contains(&width) && (1..=4096).contains(&height));
    let length = width * height * 4;
    let fd = rustix::fs::memfd_create("wadi-test", rustix::fs::MemfdFlags::CLOEXEC).unwrap();
    let mut file = std::fs::File::from(fd);
    if rgb == 0 {
        file.set_len(length.into()).unwrap();
    } else {
        file.write_all(&rgb.to_ne_bytes().repeat((width * height) as usize))
            .unwrap();
    }
    let pool = shm.create_pool(file.as_fd(), length as i32, qh, ());
    let buffer = pool.create_buffer(
        0,
        width as i32,
        height as i32,
        4 * width as i32,
        Format::Xrgb8888,
        qh,
        (),
    );
    pool.destroy();
    surface.attach(Some(&buffer), 0, 0);
    surface.damage(0, 0, width as i32, height as i32);
    surface.commit();
}
