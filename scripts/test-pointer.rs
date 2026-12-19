//! Test-only input source for scripts/headless.py. Connect explicitly to the
//! private socket so no ambient display or WAYLAND_SOCKET can receive input.
#[path = "test-connection.rs"]
mod connection;
use std::{
    error::Error,
    io::{self, BufRead},
};
use wayland_client::{
    Connection, Dispatch, QueueHandle, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{wl_pointer::ButtonState, wl_registry},
};
use wayland_protocols_wlr::virtual_pointer::v1::client::{
    zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1 as Manager,
    zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1 as Pointer,
};

struct Client;
delegate_noop!(Client: Manager);
delegate_noop!(Client: Pointer);
impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Client {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let conn = connection::private_connection()?;
    let (globals, mut queue) = registry_queue_init::<Client>(&conn)?;
    let qh = queue.handle();
    let manager: Manager = globals.bind(&qh, 1..=2, ())?;
    let pointer = manager.create_virtual_pointer(None, &qh, ());
    for (n, line) in io::stdin().lock().lines().enumerate() {
        let line = line?;
        let time = n as u32;
        match line.split_whitespace().collect::<Vec<_>>().as_slice() {
            ["warp", x, y] => pointer.motion_absolute(time, x.parse()?, y.parse()?, 2560, 720),
            ["move", x, y] => pointer.motion(time, x.parse()?, y.parse()?),
            [button, action] => {
                let code = match *button {
                    "left" => 0x110,
                    "right" => 0x111,
                    _ => return Err("unknown button".into()),
                };
                let state = match *action {
                    "down" => ButtonState::Pressed,
                    "up" => ButtonState::Released,
                    _ => return Err("unknown state".into()),
                };
                pointer.button(time, code, state);
            }
            _ => return Err("invalid test command".into()),
        }
        pointer.frame();
        queue.roundtrip(&mut Client)?;
        println!("ok");
    }
    Ok(())
}
