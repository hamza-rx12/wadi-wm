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

fn install_keymap(keyboard: &Keyboard) -> Result<(u32, u32), Box<dyn Error>> {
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
    let mask = |name| {
        1u32.checked_shl(keymap.mod_get_index(name))
            .ok_or("test keymap lacks required modifier")
    };
    Ok((
        mask(xkb::MOD_NAME_LOGO)?,
        mask(xkb::MOD_NAME_CTRL)? | mask(xkb::MOD_NAME_SHIFT)?,
    ))
}

fn main() -> Result<(), Box<dyn Error>> {
    let conn = connection::private_connection()?;
    let (globals, mut queue) = registry_queue_init::<Client>(&conn)?;
    let qh = queue.handle();
    let seat: WlSeat = globals.bind(&qh, 1..=1, ())?;
    let manager: Manager = globals.bind(&qh, 1..=1, ())?;
    let keyboard = manager.create_virtual_keyboard(&seat, &qh, ());
    let (logo, paste) = install_keymap(&keyboard)?;
    queue.roundtrip(&mut Client)?;
    println!("ready");

    let start = Instant::now();
    let mut held = None;
    for line in io::stdin().lock().lines() {
        // Linux input-event-codes.h. Only expose the keys this test needs.
        let time = start.elapsed().as_millis() as u32;
        let tap = |mods, key| {
            keyboard.modifiers(mods, 0, 0, 0);
            keyboard.key(time, key, KeyState::Pressed.into());
            keyboard.key(time, key, KeyState::Released.into());
            keyboard.modifiers(if held.is_some() { logo } else { 0 }, 0, 0, 0);
        };
        let command = line?;
        match command.as_str() {
            "hold-super" => keyboard.modifiers(logo, 0, 0, 0),
            "release-super" => keyboard.modifiers(0, 0, 0, 0),
            "hold-left" | "hold-shrink" if held.is_none() => {
                let key = if command == "hold-left" { 35 } else { 12 };
                keyboard.modifiers(logo, 0, 0, 0);
                keyboard.key(time, key, KeyState::Pressed.into());
                held = Some(key);
            }
            "release" => {
                let key = held.take().ok_or("no held key")?;
                keyboard.key(time, key, KeyState::Released.into());
                keyboard.modifiers(0, 0, 0, 0);
            }
            "interrupt" if held.is_some() => tap(logo, 30),
            "left" => tap(logo, 35),
            "right" => tap(logo, 38),
            "shrink" => tap(logo, 12),
            "close" => tap(logo, 16),
            "return" => tap(0, 28),
            "a" => tap(0, 30),
            "b" => tap(0, 48),
            "c" => tap(0, 46),
            "paste" => tap(paste, 47),
            "grow" => tap(logo, 13),
            "down" => tap(0, 108),
            _ => return Err("unknown test command or key already held".into()),
        }
        queue.roundtrip(&mut Client)?;
        println!("ok");
    }
    keyboard.destroy();
    queue.roundtrip(&mut Client)?;
    Ok(())
}
