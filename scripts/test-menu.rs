//! Optional input and xdg_popup probes for the private nested display.
use super::{Client, buffer};
use wayland_client::{
    Connection, Dispatch, QueueHandle, WEnum, delegate_noop,
    protocol::{wl_keyboard, wl_pointer, wl_seat::WlSeat, wl_surface::WlSurface},
};
use wayland_protocols::xdg::shell::client::{
    xdg_popup::{self, XdgPopup},
    xdg_positioner::{Anchor, ConstraintAdjustment as Adjust, Gravity, XdgPositioner},
    xdg_surface::{self, XdgSurface},
};

delegate_noop!(Client:ignore WlSeat);
delegate_noop!(Client:XdgPositioner);

#[derive(Default)]
pub(super) struct Input {
    pub probe: bool,
    pub seat: Option<WlSeat>,
    pub cursor: Option<super::cursor::Cursor>,
    pub gestures: super::gesture::Gestures,
    focus: Option<WlSurface>,
    hover: Option<WlSurface>,
    pub serial: u32,
    delayed: Option<u32>,
    hold: bool,
    menus: Vec<Menu>,
}

struct Menu {
    surface: WlSurface,
    xdg: XdgSurface,
    popup: XdgPopup,
    size: (u32, u32),
}

impl Client {
    fn recipient(&self, s: &Option<WlSurface>) -> &'static str {
        let Some(s) = s else { return "none" };
        if self.parent.as_ref().is_some_and(|p| p.surface == *s) {
            return "parent";
        }
        if self.dialog.as_ref().is_some_and(|p| p.surface == *s) {
            return "dialog";
        }
        match self.input.menus.iter().position(|p| p.surface == *s) {
            Some(0) => "menu",
            Some(_) => "submenu",
            None => "unknown",
        }
    }

    pub(super) fn menu(&mut self, cmd: &str, qh: &QueueHandle<Self>) {
        if cmd == "pop" {
            self.input.pop();
            return;
        }
        if cmd == "apply-position" {
            let menu = &self.input.menus[0];
            menu.xdg.ack_configure(self.input.delayed.take().unwrap());
            menu.surface.commit();
            return;
        }
        let nested = cmd == "submenu";
        let pos = self.base.create_positioner(qh, ());
        pos.set_anchor(Anchor::TopRight);
        pos.set_gravity(Gravity::BottomRight);
        pos.set_constraint_adjustment(Adjust::SlideX | Adjust::SlideY | Adjust::FlipX);
        if nested {
            pos.set_size(100, 56);
            pos.set_anchor_rect(0, 0, 144, 84);
        } else {
            pos.set_size(144, 84);
            pos.set_anchor_rect(0, 0, 20, 20);
            if cmd != "reposition" {
                pos.set_offset(1200, 640);
            }
        }
        if cmd == "reposition" {
            self.input.hold = true;
            self.input.menus[0].popup.reposition(&pos, 42);
        } else {
            let depth = self.input.menus.len();
            let surface = self.compositor.create_surface(qh, ());
            let xdg = self.base.get_xdg_surface(&surface, qh, depth);
            let parent = if nested {
                &self.input.menus[0].xdg
            } else {
                &self.parent.as_ref().or(self.dialog.as_ref()).unwrap().xdg
            };
            let popup = xdg.get_popup(Some(parent), &pos, qh, depth);
            if cmd != "tooltip" {
                let serial = if cmd == "bad-grab" {
                    0
                } else {
                    self.input.serial
                };
                popup.grab(self.input.seat.as_ref().unwrap(), serial);
            }
            surface.commit();
            self.input.menus.push(Menu {
                surface,
                xdg,
                popup,
                size: (0, 0),
            });
        }
        pos.destroy();
    }
}

impl Input {
    fn pop(&mut self) {
        let menu = self.menus.pop().unwrap();
        menu.popup.destroy();
        menu.xdg.destroy();
        menu.surface.destroy();
    }
}

impl Dispatch<XdgPopup, usize> for Client {
    fn event(
        state: &mut Self,
        popup: &XdgPopup,
        event: xdg_popup::Event,
        i: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(m) = state.input.menus.get_mut(*i).filter(|m| m.popup == *popup) else {
            return;
        };
        match event {
            xdg_popup::Event::Configure { width, height, .. } => {
                m.size = (width as u32, height as u32)
            }
            xdg_popup::Event::Repositioned { token } => println!("repositioned {token}"),
            xdg_popup::Event::PopupDone => {
                println!("done {i}");
                assert_eq!(state.input.menus.len(), i + 1);
                state.input.pop();
            }
            _ => {}
        }
    }
}

impl Dispatch<XdgSurface, usize> for Client {
    fn event(
        state: &mut Self,
        xdg: &XdgSurface,
        event: xdg_surface::Event,
        i: &usize,
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event
            && let Some(m) = state.input.menus.get(*i).filter(|m| m.xdg == *xdg)
        {
            if std::mem::take(&mut state.input.hold) {
                state.input.delayed = Some(serial);
                println!("holding popup");
                return;
            }
            xdg.ack_configure(serial);
            // A nonzero window geometry separates surface and menu origins.
            let (w, h) = m.size;
            xdg.set_window_geometry(4, 3, w as i32, h as i32);
            buffer::paint(
                &state.shm,
                &m.surface,
                w + 8,
                h + 6,
                if *i == 0 { 0xd42ab1 } else { 0x29d7a3 },
                qh,
            );
            println!("popup {i}");
        }
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for Client {
    fn event(
        state: &mut Self,
        _: &wl_keyboard::WlKeyboard,
        event: wl_keyboard::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_keyboard::Event::Enter { surface, keys, .. } => {
                if state.input.probe {
                    println!("focus {}", keys.len());
                }
                state.input.focus = Some(surface);
            }
            wl_keyboard::Event::Leave { .. } => {
                if state.input.probe {
                    println!("blur");
                }
                state.input.focus = None;
            }
            wl_keyboard::Event::RepeatInfo { rate, delay } if state.input.probe => {
                println!("repeat {rate} {delay}")
            }
            wl_keyboard::Event::Modifiers { mods_depressed, .. } if state.input.probe => {
                println!("held {}", mods_depressed != 0)
            }
            wl_keyboard::Event::Key {
                state: WEnum::Value(key_state),
                ..
            } if state.input.probe => println!("key {key_state:?}"),
            wl_keyboard::Event::Key {
                state: WEnum::Value(wl_keyboard::KeyState::Pressed),
                serial,
                key,
                ..
            } => {
                state.input.serial = serial;
                println!("key {key} {}", state.recipient(&state.input.focus));
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_pointer::WlPointer, ()> for Client {
    fn event(
        state: &mut Self,
        _: &wl_pointer::WlPointer,
        event: wl_pointer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if state.input.probe {
            state.input.gestures.pointer(&event);
        }
        match event {
            wl_pointer::Event::Enter {
                surface,
                surface_x,
                surface_y,
                serial,
            } => {
                if let Some(cursor) = &mut state.input.cursor {
                    cursor.entered = serial;
                }
                state.input.hover = Some(surface);
                println!(
                    "enter {} {surface_x} {surface_y}",
                    state.recipient(&state.input.hover)
                );
            }
            wl_pointer::Event::Leave { .. } => {
                if state.input.probe {
                    println!("leave");
                }
                state.input.hover = None;
            }
            wl_pointer::Event::Button {
                state: WEnum::Value(button),
                serial,
                ..
            } if state.input.probe => {
                if button == wl_pointer::ButtonState::Pressed {
                    state.input.serial = serial;
                }
                println!("button {button:?}");
            }
            wl_pointer::Event::Button {
                state: WEnum::Value(wl_pointer::ButtonState::Pressed),
                serial,
                ..
            } => {
                state.input.serial = serial;
                println!("click {}", state.recipient(&state.input.hover));
            }
            _ => {}
        }
    }
}
