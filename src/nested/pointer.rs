//! Input uses the last successful submission, including its content clips.
//! Smithay owns client click grabs. Only compositor bindings enter the engine.
use super::{Host, popup::Owner, wm::Input as Event};
use smithay::{
    backend::input::{
        AbsolutePositionEvent, Axis, AxisSource, ButtonState, Event as _, InputEvent,
        KeyboardKeyEvent, PointerAxisEvent, PointerButtonEvent, PointerMotionEvent,
    },
    desktop::{WindowSurfaceType, utils::under_from_surface_tree},
    input::pointer::{
        AxisFrame, ButtonEvent, CursorIcon, CursorImageStatus, MotionEvent, PointerHandle,
        RelativeMotionEvent,
    },
    reexports::{
        wayland_protocols::xdg::shell::server::xdg_toplevel::State,
        wayland_server::{Client, Resource, protocol::wl_surface::WlSurface},
    },
    utils::{Logical, Point, SERIAL_COUNTER, Serial},
};
use wadi::{
    desktop::{DragKind, Edges},
    layout::{Slot, WindowId},
};

pub(super) mod constraint;

/// The kernel's number for a middle click, which pastes the primary selection.
const BTN_MIDDLE: u32 = 0x112;
const BTN_LEFT: u32 = 0x110;

type Position = Point<f64, Logical>;
type Focus = (WlSurface, Position);

struct Hit {
    slot: Option<Slot>,
    /// The panel that was hit, also through one of its popups.
    panel: Option<WlSurface>,
    focus: Option<Focus>,
    grip: Option<Edges>,
}

/// How far outside a floating window its edges can be grabbed, and how far a
/// corner reaches along them, in logical pixels.
const GRIP: f64 = 8.;
const CORNER: f64 = 20.;

/// The edges to drag from a pixel around the content of a window. The frame is
/// what the user sees, which an app can keep smaller than its slot.
fn grip(place: &super::render::Placement, at: (i32, i32), scale: f64) -> Option<Edges> {
    let r = place.pixels;
    let (left, top) = (at.0 - r.loc.x, at.1 - r.loc.y);
    let (right, bottom) = (r.size.w - 1 - left, r.size.h - 1 - top);
    let reach = |length: f64| (length * scale).round() as i32;
    if left.min(right).min(top).min(bottom) < -reach(GRIP) {
        return None;
    }
    // On a small window each corner takes a third.
    let near = |a: i32, b: i32, size: i32| a.min(b) < reach(CORNER).min(size / 3);
    let content = place.content.unwrap_or_default();
    let beside = |at: i32, start: i32, size: i32| at < start || at >= start.saturating_add(size);
    let x = beside(at.0, content.loc.x, content.size.w) || near(left, right, r.size.w);
    let y = beside(at.1, content.loc.y, content.size.h) || near(top, bottom, r.size.h);
    Some(Edges {
        left: x && left < right,
        right: x && left >= right,
        top: y && top < bottom,
        bottom: y && top >= bottom,
    })
}
#[derive(Clone, Copy)]
struct Drag {
    id: WindowId,
    start: Position,
    button: u32,
    resize: bool,
}

pub(super) struct Pointer {
    pub(super) handle: PointerHandle<Host>,
    position: Option<Position>,
    // Where an owned cursor returns after a pause, lock or output change.
    rest: Option<Position>,
    hover: Option<Focus>,
    /// The edges that a press would drag, which the cursor shows.
    grip: Option<Edges>,
    forwarded: Vec<u32>,
    /// What received the press that is still held.
    owner: Option<Owner>,
    drag: Option<Drag>,
    time: u32,
    /// An app has asked to capture the mouse, ever.
    constraints: bool,
}

impl Pointer {
    /// No window is moved or resized.
    pub(super) fn idle(&self) -> bool {
        self.drag.is_none()
    }
    pub(super) fn dragging(&self, id: WindowId) -> bool {
        self.drag.is_some_and(|d| d.id == id)
    }

    pub(super) fn at(&self) -> Option<Position> {
        self.position
    }

    pub(super) fn new(handle: PointerHandle<Host>) -> Self {
        Self {
            handle,
            position: None,
            rest: None,
            hover: None,
            grip: None,
            forwarded: Vec::new(),
            owner: None,
            drag: None,
            time: 0,
            constraints: false,
        }
    }
}

fn shape(kind: DragKind) -> CursorIcon {
    let DragKind::Resize(e) = kind else {
        return CursorIcon::Grabbing;
    };
    match (e.left, e.right, e.top, e.bottom) {
        (true, _, true, _) => CursorIcon::NwResize,
        (_, true, true, _) => CursorIcon::NeResize,
        (true, _, _, true) => CursorIcon::SwResize,
        (_, true, _, true) => CursorIcon::SeResize,
        (true, ..) => CursorIcon::WResize,
        (_, true, ..) => CursorIcon::EResize,
        (_, _, true, _) => CursorIcon::NResize,
        _ => CursorIcon::SResize,
    }
}

/// The surface drawn under a position, with the origin that gives the client
/// its own coordinates.
fn surface_at(
    root: &WlSurface,
    projection: super::outputs::Projection,
    at: Position,
    start: smithay::utils::Point<i32, smithay::utils::Physical>,
) -> Option<(WlSurface, Position)> {
    let local = projection.local(at, start);
    let (surface, offset) = under_from_surface_tree(root, local, (0, 0), WindowSurfaceType::ALL)?;
    Some((surface, at - (local - offset.to_f64())))
}

impl Host {
    pub(super) fn input<B: smithay::backend::input::InputBackend>(&mut self, input: InputEvent<B>) {
        match input {
            InputEvent::Keyboard { event } => {
                self.key(event.key_code(), event.state(), event.time_msec())
            }
            InputEvent::PointerMotionAbsolute { event } => {
                self.motion((event.x(), event.y()).into(), event.time_msec())
            }
            InputEvent::PointerMotion { event } => {
                let motion = RelativeMotionEvent {
                    delta: event.delta(),
                    delta_unaccel: event.delta_unaccel(),
                    utime: event.time(),
                };
                self.relative_motion(&motion);
            }
            InputEvent::PointerButton { event } => {
                self.button(event.button_code(), event.state(), event.time_msec())
            }
            InputEvent::PointerAxis { event }
                if self.active && self.managed() && self.pointer.drag.is_none() =>
            {
                let mut frame = AxisFrame::new(event.time_msec()).source(event.source());
                for axis in [Axis::Horizontal, Axis::Vertical] {
                    if let Some(steps) = event.amount_v120(axis).filter(|v| *v != 0.) {
                        frame = frame
                            .v120(axis, steps.round() as i32)
                            .value(axis, steps / 120. * 15.);
                    } else if let Some(value) = event.amount(axis) {
                        let finger = event.source() == AxisSource::Finger;
                        if value != 0. {
                            let speed = if finger {
                                self.touchpad.scroll_speed()
                            } else {
                                1.
                            };
                            frame = frame
                                .value(axis, value * speed)
                                .relative_direction(axis, event.relative_direction(axis));
                        } else if finger {
                            // Apps start their momentum when the fingers lift.
                            frame = frame.stop(axis);
                        }
                    }
                }
                let pointer = self.pointer.handle.clone();
                pointer.axis(self, frame);
                pointer.frame(self);
            }
            other => self.gesture(other),
        }
    }

    fn hit(&self, at: Position) -> Option<Hit> {
        self.hit_with(at, true)
    }
    /// Without grips, a place beside a window belongs to what is below it.
    fn hit_with(&self, at: Position, grips: bool) -> Option<Hit> {
        if let Some(screen) = &self.screen {
            let head = self
                .outputs
                .heads
                .iter()
                .find(|h| h.projection.bounds().to_f64().contains(at))?;
            let (s, origin) = under_from_surface_tree(
                screen.root(head.id)?,
                at,
                head.projection.bounds().loc,
                WindowSurfaceType::ALL,
            )?;
            return Some(Hit {
                slot: None,
                panel: None,
                focus: Some((s, origin.to_f64())),
                grip: None,
            });
        }
        self.panel_popup_hit(at)
            .or_else(|| self.panel_hit(at, true))
            .or_else(|| self.window_hit(at, grips))
            .or_else(|| self.panel_hit(at, false))
            .filter(|hit| self.reachable(hit))
    }
    /// An open menu keeps clicks to itself, but not what is dragged out of it.
    fn reachable(&self, hit: &Hit) -> bool {
        let window = || Some(self.mapped.get(&hit.slot?.id)?.top.wl_surface());
        let root = hit.panel.as_ref().or_else(window);
        self.clipboard.dragging() || root.is_none_or(|root| self.popups.allows(root))
    }
    fn panel_popup_hit(&self, at: Position) -> Option<Hit> {
        self.panel_popups().into_iter().rev().find_map(|shown| {
            let projection = shown.head.projection;
            let root = shown.popup.surface.wl_surface();
            let inside = shown.pixels?.contains(projection.pixel(at));
            let focus = inside.then(|| surface_at(root, projection, at, shown.start))??;
            Some(Hit {
                slot: None,
                panel: Some(shown.panel.surface.wl_surface().clone()),
                focus: Some(focus),
                grip: None,
            })
        })
    }
    fn panel_hit(&self, at: Position, above: bool) -> Option<Hit> {
        for p in self
            .panels
            .items
            .iter()
            .rev()
            .filter(|p| self.panel_shown(p) && p.above() == above)
        {
            let root = p.surface.wl_surface();
            let Some(head) = self.outputs.get(p.head) else {
                continue;
            };
            let (start, content) = head.projection.surface(
                p.bounds.loc.into(),
                smithay::utils::Rectangle::from_size(p.bounds.size),
            );
            let pixel = head.projection.pixel(at);
            if content.contains(pixel)
                && head.projection.pixels.contains(pixel)
                && let focus @ Some(_) = surface_at(root, head.projection, at, start)
            {
                return Some(Hit {
                    slot: None,
                    panel: Some(root.clone()),
                    focus,
                    grip: None,
                });
            }
        }
        None
    }
    fn window_hit(&self, at: Position, grips: bool) -> Option<Hit> {
        // A press beside an open menu closes that menu.
        let grips = grips && self.popups.grabbed().is_none();
        for place in self.presented.iter().rev() {
            // Compare pixels, so a click lands on what is drawn there.
            let Some(head) = self.outputs.get(place.head) else {
                continue;
            };
            let pixel = head.projection.pixel(at);
            let inside = place.pixels.contains(pixel);
            let area = place.slot.work_area();
            let edges = if grips
                && place.slot.floating
                && place.popup.is_none()
                // Bars and other displays keep their own edge.
                && smithay::utils::Rectangle::<i32, Logical>::new(
                    (area.x, area.y).into(),
                    (area.width, area.height).into(),
                )
                .to_f64()
                .contains(at)
                && !place.content.is_some_and(|clip| clip.contains(pixel))
                && !self.covers.iter().any(|&(_, id)| id == place.slot.id)
            {
                grip(place, (pixel.x, pixel.y), head.projection.scale.factor())
            } else {
                None
            };
            if !inside && edges.is_none() {
                continue;
            }
            let Some(view) = self.mapped.get(&place.slot.id) else {
                continue;
            };
            if !view.top.alive() {
                continue;
            }
            let Some(root) = self.layer_surface(place) else {
                continue;
            };
            let focus = if place.content.is_some_and(|clip| clip.contains(pixel)) {
                let focus @ Some(_) = surface_at(root, head.projection, at, place.start) else {
                    continue;
                };
                focus
            } else {
                None
            }; // Host border, never pass a click through to a covered client.
            return Some(Hit {
                slot: Some(place.slot),
                panel: None,
                focus,
                grip: edges,
            });
        }
        None
    }

    pub(super) fn motion(&mut self, at: Position, time: u32) {
        let Some(at) = self
            .outputs
            .heads
            .iter()
            .find_map(|h| h.projection.logical(at))
        else {
            // Outside an outer window the pointer is gone. An owned one stays.
            if !self.cursor.own {
                self.cancel_pointer();
            }
            return;
        };
        if let Some(at) = self.constrain(at) {
            self.move_pointer(at, time);
        }
    }

    // The first movement starts from the middle of the first output.
    pub(super) fn relative_motion(&mut self, motion: &RelativeMotionEvent) {
        self.send_relative(motion);
        if !self.move_by(motion.delta, (motion.utime / 1000) as u32) {
            // Nothing else ends this group of events.
            self.pointer.handle.clone().frame(self);
        }
    }

    /// Whether the app heard of a new position.
    fn move_by(&mut self, delta: Position, time: u32) -> bool {
        let heads = &self.outputs.heads;
        let Some(from) = self.pointer.position.or(self.pointer.rest).or_else(|| {
            let area = heads.first()?.projection.area;
            Some(
                (
                    f64::from(area.x) + f64::from(area.width) / 2.,
                    f64::from(area.y) + f64::from(area.height) / 2.,
                )
                    .into(),
            )
        }) else {
            return false;
        };
        super::outputs::confine(from + delta, heads.iter().map(|h| h.projection))
            .and_then(|at| self.constrain(at))
            .is_some_and(|at| self.move_pointer(at, time))
    }

    /// Bring an owned cursor back onto the outputs that exist now. The next
    /// submission establishes hover, as nothing current was presented yet.
    pub(super) fn restore_pointer(&mut self) {
        if self.cursor.own
            && self.active
            && let Some(from) = self.pointer.position.or(self.pointer.rest)
        {
            // Without outputs there is no position, only the memory of one.
            self.pointer.rest = Some(from);
            self.pointer.position =
                super::outputs::confine(from, self.outputs.heads.iter().map(|h| h.projection));
            self.cursor.changed = true;
        }
    }

    fn move_pointer(&mut self, at: Position, time: u32) -> bool {
        if self.pointer.position == Some(at) {
            return false;
        }
        self.pointer.position = Some(at);
        self.cursor.changed |= self.cursor.drawn();
        self.pointer.time = time;
        if !self.active || !self.managed() {
            return false;
        }
        if let Some(drag) = self.pointer.drag {
            let delta = at - drag.start;
            self.dispatch(Event::Drag {
                id: drag.id,
                delta: (delta.x.round() as i32, delta.y.round() as i32),
            });
            return false;
        }
        if self.clipboard.dragging() {
            self.drag_over();
            return false;
        }
        let hit = self.hit(at);
        self.pointer.grip = hit.as_ref().and_then(|h| h.grip);
        self.point(at, hit.and_then(|h| h.focus));
        true
    }

    fn point(&mut self, at: Position, focus: Option<Focus>) {
        let pointer = self.pointer.handle.clone();
        // The window may move below a locked pointer, but the app must not
        // hear of a movement. Forget the hover, so that the first event after
        // the lock tells it where the pointer is now.
        if let Some((surface, _)) = &focus
            && self.locks(surface)
        {
            self.pointer.hover = None;
            return;
        }
        // While Smithay holds a client grab it uses the press origin. Force
        // a fresh local coordinate on release even if only the origin moved.
        self.pointer.hover = if self.pointer.forwarded.is_empty() {
            focus.clone()
        } else {
            None
        };
        if focus.is_some() && pointer.current_focus().is_none() {
            // The app sets its own next. Do not leave an edge cursor until then.
            self.set_cursor(CursorImageStatus::default_named());
        }
        pointer.motion(
            self,
            focus,
            &MotionEvent {
                location: at,
                serial: SERIAL_COUNTER.next_serial(),
                time: self.pointer.time,
            },
        );
        pointer.frame(self);
        if self.pointer.forwarded.is_empty() && self.pointer.handle.current_focus().is_none() {
            let icon = self.pointer.grip.map(|e| shape(DragKind::Resize(e)));
            self.set_cursor(CursorImageStatus::Named(icon.unwrap_or_default()));
        }
        self.update_constraint();
    }

    /// An app follows a drag of its own or of another app, not the pointer.
    pub(super) fn drag_over(&mut self) {
        let Some(at) = self.pointer.position else {
            return;
        };
        let focus = self.hit_with(at, false).and_then(|h| h.focus);
        let focus = focus.map(|(surface, origin)| (surface, at - origin));
        let mods = self.keyboard.modifier_state();
        self.clipboard.drag_to(focus, self.pointer.time, &mods);
        self.drag_cursor();
    }

    /// The button of a single press that this app still holds. GTK 3 and Firefox
    /// name their latest event, which is the focus that a click has brought.
    pub(super) fn press_of(&self, client: &Client, serial: Serial) -> Option<u32> {
        let &[button] = self.pointer.forwarded.as_slice() else {
            return None;
        };
        let press = self.pointer.handle.grab_start_data()?;
        let owner = press.focus.and_then(|(surface, _)| surface.client());
        (self.active
            && self.managed()
            && self.screen.is_none()
            && (self.pointer.handle.has_grab(serial)
                || self.clipboard.recent(&client.id(), serial.into()))
            && owner.as_ref() == Some(client))
        .then_some(button)
    }

    pub(super) fn refresh_pointer(&mut self) {
        if self.clipboard.dragging() {
            return self.drag_over();
        }
        if self.active
            && self.managed()
            && self.pointer.drag.is_none()
            && self.pointer.forwarded.is_empty()
            && let Some(at) = self.pointer.position
        {
            let hit = self.hit(at);
            let grip = hit.as_ref().and_then(|h| h.grip);
            let focus = hit.and_then(|h| h.focus);
            if std::mem::replace(&mut self.pointer.grip, grip) != grip
                || self.pointer.hover != focus
                || self.pointer.handle.current_focus().as_ref() != focus.as_ref().map(|f| &f.0)
            {
                self.point(at, focus);
            }
        }
    }

    pub(super) fn button(&mut self, button: u32, state: ButtonState, time: u32) {
        if !self.active || !self.managed() {
            return;
        }
        self.pointer.time = time;
        if let Some(drag) = self.pointer.drag {
            if button == drag.button && state == ButtonState::Released {
                self.end_drag();
                self.refresh_pointer();
            }
            return;
        }
        if let Some(held) = self.clipboard.drag_button() {
            if button == held && state == ButtonState::Released {
                self.finish_drag();
            }
            return;
        }
        if state == ButtonState::Released {
            let Some(index) = self.pointer.forwarded.iter().position(|b| *b == button) else {
                return;
            };
            self.pointer.forwarded.swap_remove(index);
        } else {
            if self.pointer.forwarded.is_empty() {
                let Some(at) = self.pointer.position else {
                    return;
                };
                let mods = self.keyboard.modifier_state();
                let plain = !(mods.logo || mods.shift || mods.alt || mods.ctrl);
                let Some(hit) = self.hit_with(at, button == BTN_LEFT && plain) else {
                    if let Some(owner) = self.popups.grabbed().map(|p| p.owner.clone()) {
                        self.dismiss_owner(&owner);
                        self.sync_focus();
                        self.refresh_pointer();
                    }
                    return;
                };
                let Some(slot) = hit.slot else {
                    if self.screen.is_none() {
                        self.panels.selected = hit.panel.clone();
                    }
                    self.sync_focus();
                    self.point(at, hit.focus);
                    self.pointer.owner = hit.panel.map(Owner::Panel);
                    self.pointer.forwarded.push(button);
                    self.forward_button(button, state, time);
                    return;
                };
                if self.panels.selected.take().is_some() {
                    self.sync_focus();
                }
                let key = crate::input::Key {
                    symbol: button,
                    logo: mods.logo,
                    shift: mods.shift,
                    alt: mods.alt,
                    ctrl: mods.ctrl,
                };
                let covering = self.covers.iter().any(|&(_, id)| id == slot.id);
                if !covering
                    && self.popups.grabbed().is_none()
                    && !mods.iso_level3_shift
                    && !mods.iso_level5_shift
                    && (self.engine.move_window == Some(key) || self.engine.resize == Some(key))
                {
                    let kind = if self.engine.resize == Some(key) {
                        DragKind::Resize(Edges {
                            bottom: true,
                            right: true,
                            ..Edges::default()
                        })
                    } else {
                        DragKind::Move
                    };
                    self.begin_drag(slot, at, button, kind);
                    return;
                }
                // Another click may still be in flight, even when this
                // window is the last confirmed focus.
                if self.popups.grabbed().is_none()
                    && (self.engine.busy() || self.engine.decisions().focus() != Some(slot.id))
                {
                    self.dispatch(Event::Focus(slot.id));
                }
                if let Some(edges) = hit.grip
                    && self.managed()
                {
                    self.begin_drag(slot, at, button, DragKind::Resize(edges));
                    return;
                }
                if hit.focus.is_none() || !self.managed() {
                    return;
                }
                // The outer window can gain focus and receive a press before
                // the next redraw. Establish the nested enter first.
                if self.pointer.hover != hit.focus {
                    self.point(at, hit.focus);
                }
                self.pointer.owner = Some(Owner::Window(slot.id));
            }
            self.pointer.forwarded.push(button);
        }
        self.forward_button(button, state, time);
        if self.pointer.forwarded.is_empty() {
            self.pointer.owner = None;
            self.refresh_pointer();
        }
    }

    fn forward_button(&mut self, button: u32, state: ButtonState, time: u32) {
        let pointer = self.pointer.handle.clone();
        let serial = SERIAL_COUNTER.next_serial();
        if self.screen.is_none()
            && let Some(target) = pointer.current_focus()
        {
            let pastes = button == BTN_MIDDLE && state == ButtonState::Pressed;
            self.clipboard.button(&target, serial, pastes);
        }
        if state == ButtonState::Pressed
            && let Some(owner) = self.pointer.owner.clone()
        {
            self.popups.pressed(serial, owner);
        }
        pointer.button(
            self,
            &ButtonEvent {
                serial,
                button,
                state,
                time,
            },
        );
        pointer.frame(self);
    }

    /// An app asks to continue its current press as a move or resize. Only
    /// the single press that it still holds on this window can do that.
    pub(super) fn client_drag(&mut self, root: &WlSurface, serial: Serial, kind: DragKind) {
        let pointer = self.pointer.handle.clone();
        let Some(id) = self.id(root) else {
            return;
        };
        let &[button] = self.pointer.forwarded.as_slice() else {
            return;
        };
        if self.screen.is_some()
            || !self.active
            || !self.managed()
            || self.pointer.owner != Some(Owner::Window(id))
            || self.popups.grabbed().is_some()
            || self.covers.iter().any(|&(_, cover)| cover == id)
            || !pointer.has_grab(serial)
        {
            return;
        }
        let window = |p: &&super::render::Placement| p.slot.id == id && p.popup.is_none();
        if let Some(sample) = self.presented.iter().find(window).map(|p| p.slot)
            && let Some(press) = pointer.grab_start_data()
        {
            self.begin_drag(sample, press.location, button, kind);
        }
    }

    fn begin_drag(&mut self, sample: Slot, start: Position, button: u32, kind: DragKind) {
        let moving = self
            .mapped
            .get(&sample.id)
            .is_some_and(|v| v.slot != Some(sample));
        let grip = sample.outer_rect().map(|r| {
            let within = |at: f64, start: i32, length| (at as i32 - start).clamp(0, length);
            (
                within(start.x, r.x, r.width),
                within(start.y, r.y, r.height),
            )
        });
        self.dispatch(Event::BeginDrag {
            sample,
            moving,
            kind,
            grip: grip.unwrap_or_default(),
        });
        if self.managed() && self.engine.dragging(sample.id) {
            self.pointer.drag = Some(Drag {
                id: sample.id,
                start,
                button,
                resize: kind != DragKind::Move,
            });
            self.pointer.grip = None;
            self.take_press();
            self.set_cursor(CursorImageStatus::Named(shape(kind)));
            if kind != DragKind::Move {
                self.resizing(sample.id, true);
            }
        }
    }

    /// The app loses the pointer, and with it a press of its own.
    pub(super) fn take_press(&mut self) {
        // It must not hear of a movement during a lock.
        self.update_constraint();
        if let Some(at) = self.pointer.position {
            self.point(at, None);
        }
        if !self.pointer.forwarded.is_empty() {
            let pointer = self.pointer.handle.clone();
            let serial = SERIAL_COUNTER.next_serial();
            let time = self.pointer.time;
            pointer.unset_grab(self, serial, time);
            // No app has the pointer now, but Smithay counts what is held and
            // would keep the next click going.
            for button in std::mem::take(&mut self.pointer.forwarded) {
                let state = ButtonState::Released;
                pointer.button(
                    self,
                    &ButtonEvent {
                        serial,
                        button,
                        state,
                        time,
                    },
                );
            }
            pointer.frame(self);
            self.pointer.owner = None;
        }
    }

    fn resizing(&self, id: WindowId, active: bool) {
        if let Some(view) = self.mapped.get(&id)
            && view.top.alive()
        {
            view.top.with_pending_state(|s| {
                if active {
                    s.states.set(State::Resizing);
                } else {
                    s.states.unset(State::Resizing);
                }
            });
            view.top.send_pending_configure();
        }
    }

    pub(super) fn end_drag(&mut self) {
        if let Some(drag) = self.pointer.drag.take() {
            if drag.resize {
                self.resizing(drag.id, false);
            }
            self.set_cursor(CursorImageStatus::default_named());
            self.dispatch(Event::EndDrag(drag.id));
        }
    }
    pub(super) fn validate_drag(&mut self) {
        if self
            .pointer
            .drag
            .is_some_and(|d| !self.engine.dragging(d.id))
        {
            self.end_drag();
        }
    }
    pub(super) fn forget_surface_pointer(&mut self, root: &WlSurface) {
        let Some(mut target) = self.pointer.handle.current_focus() else {
            return;
        };
        while let Some(parent) = smithay::wayland::compositor::get_parent(&target) {
            target = parent;
        }
        if &target == root {
            let position = self.pointer.position;
            self.cancel_pointer();
            self.pointer.position = position;
        }
    }

    pub(super) fn forget_pointer(&mut self, id: WindowId) {
        if self.pointer.drag.is_some_and(|d| d.id == id) {
            self.end_drag();
        }
        if self.pointer.owner == Some(Owner::Window(id)) {
            let position = self.pointer.position;
            self.cancel_pointer();
            self.pointer.position = position;
        }
    }
    pub(super) fn cancel_pointer(&mut self) {
        self.end_drag();
        self.cancel_drag();
        while let Some(button) = self.pointer.forwarded.pop() {
            self.forward_button(button, ButtonState::Released, self.pointer.time);
        }
        self.pointer.owner = None;
        self.pointer.grip = None;
        if let Some(at) = self.pointer.position.take() {
            self.pointer.rest = Some(at);
            self.cursor.changed |= self.cursor.drawn();
            self.point(at, None);
        }
        // Ending grabs and hover does not move a cursor this host owns.
        self.restore_pointer();
    }
}
