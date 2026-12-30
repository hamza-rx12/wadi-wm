//! Popups of a layer panel, and who receives the pointer and the keyboard.
use super::{Client, Kind, Panel, anchor};
use std::error::Error;
use wayland_client::{
    Connection, Dispatch, QueueHandle, WEnum, delegate_noop,
    globals::GlobalList,
    protocol::{
        wl_compositor::WlCompositor, wl_keyboard, wl_pointer, wl_region::WlRegion, wl_seat::WlSeat,
        wl_surface::WlSurface,
    },
};
use wayland_protocols::xdg::shell::client::{
    xdg_popup::{self, XdgPopup},
    xdg_positioner::{Anchor, ConstraintAdjustment as Adjust, Gravity, XdgPositioner},
    xdg_surface::{self, XdgSurface},
    xdg_wm_base::{self, XdgWmBase},
};
use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::Anchor as Edges;

/// How far a shadow reaches around a popup that asks for one.
const SHADOW: i32 = 10;

pub(super) struct Popup {
    pub xdg: XdgSurface,
    pub popup: XdgPopup,
    size: (i32, i32),
    shadow: bool,
    /// It asks for a picture and never brings one.
    empty: bool,
}

pub(super) struct Input {
    seat: WlSeat,
    serial: u32,
    hover: Option<WlSurface>,
    focus: Option<WlSurface>,
}

delegate_noop!(Client: ignore WlSeat);
delegate_noop!(Client: WlRegion);
delegate_noop!(Client: XdgPositioner);

impl Client {
    pub(super) fn listen(
        &mut self,
        globals: &GlobalList,
        qh: &QueueHandle<Self>,
    ) -> Result<(), Box<dyn Error>> {
        let seat: WlSeat = globals.bind(qh, 1..=1, ())?;
        seat.get_pointer(qh, ());
        seat.get_keyboard(qh, ());
        self.input = Some(Input {
            seat,
            serial: 0,
            hover: None,
            focus: None,
        });
        Ok(())
    }

    fn name(&self, surface: &Option<WlSurface>) -> &str {
        let mut panels = self.panels.iter();
        let found = panels.find(|(_, p)| Some(&p.surface) == surface.as_ref());
        found.map_or("nothing", |(name, _)| name)
    }

    /// PARENT X Y W H of the anchor, ANCHOR GRAVITY WIDTH HEIGHT COLOR and flags.
    pub(super) fn popup(
        &mut self,
        globals: &GlobalList,
        compositor: &WlCompositor,
        name: &str,
        args: &[&str],
        qh: &QueueHandle<Self>,
    ) -> Result<(), Box<dyn Error>> {
        let base: XdgWmBase = globals.bind(qh, 1..=3, ())?;
        let has = |flag| args.contains(&flag);
        let number = |i: usize| args[i].parse::<i32>().unwrap();
        let pos = base.create_positioner(qh, ());
        pos.set_anchor_rect(number(1), number(2), number(3), number(4));
        let side = |edges: Edges| {
            [Edges::Top, Edges::Bottom, Edges::Left, Edges::Right].map(|e| edges.contains(e))
        };
        pos.set_anchor(match side(anchor(args[5])) {
            [true, _, true, _] => Anchor::TopLeft,
            [true, _, _, true] => Anchor::TopRight,
            [_, true, true, _] => Anchor::BottomLeft,
            [_, true, _, true] => Anchor::BottomRight,
            _ => panic!("the anchor is a corner"),
        });
        pos.set_gravity(match side(anchor(args[6])) {
            [true, _, true, _] => Gravity::TopLeft,
            [true, _, _, true] => Gravity::TopRight,
            [_, true, true, _] => Gravity::BottomLeft,
            [_, true, _, true] => Gravity::BottomRight,
            _ => panic!("the gravity is a corner"),
        });
        pos.set_size(number(7), number(8));
        let mut adjust = Adjust::empty();
        if has("flip") {
            adjust |= Adjust::FlipX | Adjust::FlipY;
        }
        if has("slide") {
            adjust |= Adjust::SlideX | Adjust::SlideY;
        }
        pos.set_constraint_adjustment(adjust);
        if has("reactive") {
            pos.set_reactive();
        }
        if let Some(panel) = self.panels.get(name) {
            let Kind::Popup(old) = &panel.kind else {
                return Err("not a popup".into());
            };
            old.popup.reposition(&pos, 7);
            pos.destroy();
            return Ok(());
        }
        let surface = compositor.create_surface(qh, ());
        let xdg = base.get_xdg_surface(&surface, qh, name.to_string());
        let parent = self.panels.get(args[0]).ok_or("no such parent")?;
        let grab = |popup: &XdgPopup| {
            if (has("grab") || has("bad"))
                && let Some(input) = &self.input
            {
                popup.grab(&input.seat, if has("bad") { 0 } else { input.serial });
            }
        };
        let popup = match &parent.kind {
            Kind::Popup(p) => {
                let popup = xdg.get_popup(Some(&p.xdg), &pos, qh, name.to_string());
                grab(&popup);
                popup
            }
            Kind::Panel(role) => {
                let popup = xdg.get_popup(None, &pos, qh, name.to_string());
                // Some toolkits ask for everything before they name the panel.
                if has("early") {
                    grab(&popup);
                    pos.set_offset(30, 0);
                    popup.reposition(&pos, 8);
                }
                if !has("orphan") {
                    role.get_popup(&popup);
                }
                if !has("early") {
                    grab(&popup);
                }
                popup
            }
        };
        pos.destroy();
        if has("shadow") {
            // Clicks on the shadow belong to what is below it.
            let region = compositor.create_region(qh, ());
            region.add(SHADOW, SHADOW, number(7), number(8));
            surface.set_input_region(Some(&region));
            region.destroy();
        }
        surface.commit();
        let panel = Panel {
            kind: Kind::Popup(Popup {
                xdg,
                popup,
                size: (0, 0),
                shadow: has("shadow"),
                empty: has("empty"),
            }),
            surface,
            size: (0, 0),
            color: u32::from_str_radix(args[9], 16)?,
            patches: Vec::new(),
            child: None,
        };
        self.panels.insert(name.to_string(), panel);
        Ok(())
    }
}

impl Popup {
    pub fn destroy(&self) {
        self.popup.destroy();
        self.xdg.destroy();
    }
}

impl Dispatch<XdgWmBase, ()> for Client {
    fn event(
        _: &mut Self,
        base: &XdgWmBase,
        event: xdg_wm_base::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            base.pong(serial);
        }
    }
}

impl Dispatch<XdgPopup, String> for Client {
    fn event(
        state: &mut Self,
        popup: &XdgPopup,
        event: xdg_popup::Event,
        name: &String,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(panel) = state.panels.get_mut(name) else {
            return;
        };
        let Kind::Popup(old) = &mut panel.kind else {
            return;
        };
        if old.popup != *popup {
            return;
        }
        match event {
            xdg_popup::Event::Configure {
                x,
                y,
                width,
                height,
            } => {
                old.size = (width, height);
                println!("popup {name} {x} {y} {width} {height}");
            }
            xdg_popup::Event::Repositioned { token } => println!("repositioned {name} {token}"),
            xdg_popup::Event::PopupDone => {
                println!("done {name}");
                old.destroy();
                panel.surface.destroy();
                state.panels.remove(name);
            }
            _ => {}
        }
    }
}

impl Dispatch<XdgSurface, String> for Client {
    fn event(
        state: &mut Self,
        xdg: &XdgSurface,
        event: xdg_surface::Event,
        name: &String,
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event
            && let Some(panel) = state.panels.get_mut(name)
            && let Kind::Popup(popup) = &panel.kind
            && popup.xdg == *xdg
        {
            if popup.empty {
                return;
            }
            xdg.ack_configure(serial);
            let (w, h) = popup.size;
            panel.size = (w, h);
            if popup.shadow {
                xdg.set_window_geometry(SHADOW, SHADOW, w, h);
                panel.size = (w + 2 * SHADOW, h + 2 * SHADOW);
            }
            panel.paint(&state.shm, [0, 0, panel.size.0, panel.size.1], qh);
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
        let Some(input) = &mut state.input else {
            return;
        };
        match event {
            wl_keyboard::Event::Enter { surface, .. } => {
                input.focus = Some(surface);
                println!("focus {}", state.name(&state.input.as_ref().unwrap().focus));
            }
            wl_keyboard::Event::Leave { .. } => {
                input.focus = None;
                println!("blur");
            }
            wl_keyboard::Event::Key {
                state: WEnum::Value(wl_keyboard::KeyState::Pressed),
                serial,
                key,
                ..
            } => {
                input.serial = serial;
                let name = state.name(&state.input.as_ref().unwrap().focus);
                println!("key {key} {name}");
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
        let Some(input) = &mut state.input else {
            return;
        };
        match event {
            wl_pointer::Event::Enter {
                surface,
                surface_x,
                surface_y,
                ..
            } => {
                input.hover = Some(surface);
                let name = state.name(&state.input.as_ref().unwrap().hover);
                println!("enter {name} {surface_x} {surface_y}");
            }
            wl_pointer::Event::Leave { .. } => input.hover = None,
            wl_pointer::Event::Button {
                state: WEnum::Value(wl_pointer::ButtonState::Pressed),
                serial,
                ..
            } => {
                input.serial = serial;
                println!("click {}", state.name(&state.input.as_ref().unwrap().hover));
            }
            _ => {}
        }
    }
}
