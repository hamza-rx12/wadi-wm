//! A persistent PC keyboard for the client tests. Use real evdev codes so
//! Wayland and X11 clients agree on unbound input even with separate maps.
#[path = "test-connection.rs"]
mod connection;

use rustix::fs::{MemfdFlags, memfd_create};
use std::{
    error::Error,
    fs::File,
    io::{self, BufRead, Seek, Write},
    os::fd::AsFd,
    time::Instant,
};
use wayland_client::{
    Connection, Dispatch, QueueHandle, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{wl_keyboard::KeyState, wl_registry, wl_seat::WlSeat},
};
use xkbcommon::xkb;

mod protocol {
    use ::wayland_client;
    use wayland_client::protocol::*;
    pub mod __interfaces {
        use wayland_client::protocol::__interfaces::*;
        wayland_scanner::generate_interfaces!("protocols/test/virtual-keyboard-unstable-v1.xml");
    }
    use self::__interfaces::*;
    wayland_scanner::generate_client_code!("protocols/test/virtual-keyboard-unstable-v1.xml");
}
use protocol::{
    zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1 as Manager,
    zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1 as Keyboard,
};

struct Client;
delegate_noop!(Client: Manager);
delegate_noop!(Client: Keyboard);
delegate_noop!(Client: ignore WlSeat);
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

fn install_keymap(keyboard: &Keyboard) -> Result<u32, Box<dyn Error>> {
    let context = xkb::Context::new(xkb::CONTEXT_NO_ENVIRONMENT_NAMES);
    let keymap = xkb::Keymap::new_from_names(
        &context,
        "evdev",
        "pc105",
        "us",
        "",
        None,
        xkb::KEYMAP_COMPILE_NO_FLAGS,
    )
    .ok_or("cannot compile US test keymap")?;
    let mut text = keymap.get_as_string(xkb::KEYMAP_FORMAT_TEXT_V1);
    text.push('\0');
    let mut file = File::from(memfd_create("wadi-test-keymap", MemfdFlags::CLOEXEC)?);
    file.write_all(text.as_bytes())?;
    file.rewind()?;
    keyboard.keymap(
        xkb::KEYMAP_FORMAT_TEXT_V1,
        file.as_fd(),
        text.len().try_into()?,
    );
    Ok(1u32
        .checked_shl(keymap.mod_get_index(xkb::MOD_NAME_LOGO))
        .ok_or("keymap lacks Super")?)
}

fn main() -> Result<(), Box<dyn Error>> {
    let conn = connection::private_connection()?;
    let (globals, mut queue) = registry_queue_init::<Client>(&conn)?;
    let qh = queue.handle();
    let seat: WlSeat = globals.bind(&qh, 1..=1, ())?;
    let manager: Manager = globals.bind(&qh, 1..=1, ())?;
    let keyboard = manager.create_virtual_keyboard(&seat, &qh, ());
    let logo = install_keymap(&keyboard)?;
    queue.roundtrip(&mut Client)?;
    println!("ready");

    let start = Instant::now();
    for line in io::stdin().lock().lines() {
        // Linux input-event-codes.h. Only expose the keys this test needs.
        let (mods, key) = match line?.as_str() {
            "hold-super" => (logo, None),
            "release-super" => (0, None),
            "shrink" => (logo, Some(12)),
            "close" => (logo, Some(16)),
            "return" => (0, Some(28)),
            "a" => (0, Some(30)),
            "down" => (0, Some(108)),
            _ => return Err("unknown test command".into()),
        };
        keyboard.modifiers(mods, 0, 0, 0);
        if let Some(key) = key {
            let time = start.elapsed().as_millis() as u32;
            keyboard.key(time, key, KeyState::Pressed.into());
            keyboard.key(time, key, KeyState::Released.into());
            keyboard.modifiers(0, 0, 0, 0);
        }
        queue.roundtrip(&mut Client)?;
        println!("ok");
    }
    keyboard.destroy();
    queue.roundtrip(&mut Client)?;
    Ok(())
}
