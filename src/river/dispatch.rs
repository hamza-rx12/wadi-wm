//! Server observations accumulate here. Only the start events commit policy.
use super::{protocol::*, seat::LayerFocus, *};
use crate::input::Key;
use river_layer_shell_seat_v1::RiverLayerShellSeatV1;
use river_seat_v1::RiverSeatV1;
use river_window_v1::RiverWindowV1;
use river_xkb_binding_v1::RiverXkbBindingV1;
use std::sync::atomic::{AtomicU64, Ordering};
use wayland_client::{Proxy, delegate_noop, event_created_child};

delegate_noop!(State: river_node_v1::RiverNodeV1);
delegate_noop!(State: RiverXkbBindingsV1);
delegate_noop!(State: RiverLayerShellV1);

// Child data is assigned before dispatch, without access to State.
fn next_id() -> WindowId {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    WindowId(NEXT.fetch_add(1, Ordering::Relaxed))
}

impl Dispatch<Manager, ()> for State {
    event_created_child!(State,Manager,[
        river_window_manager_v1::EVT_WINDOW_OPCODE => (RiverWindowV1,next_id()),
        river_window_manager_v1::EVT_OUTPUT_OPCODE => (RiverOutputV1,()),
        river_window_manager_v1::EVT_SEAT_OPCODE => (RiverSeatV1,()),
    ]);

    fn event(
        state: &mut Self,
        manager: &Manager,
        event: river_window_manager_v1::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        use river_window_manager_v1::Event::*;
        match event {
            Unavailable => {
                state.finish(manager);
                state.result = Some(Err(
                    "River window management unavailable. Is another manager running?",
                ));
            }
            Finished => {
                state.finish(manager);
                state.result = Some(if state.engine.failed() {
                    Err("policy failure during window management")
                } else {
                    Ok(())
                });
            }
            ManageStart => state.manage(manager, qh),
            RenderStart => state.render(manager),
            SessionLocked => {
                state.locked = true;
                state.recovery = None;
                if let Some(marker) = &state.lock_marker {
                    marker.record(true);
                }
                if state.trace {
                    diagnostic!("session locked");
                }
                for s in &mut state.seats {
                    s.focused = None;
                }
            }
            SessionUnlocked => {
                state.locked = false;
                if let Some(marker) = &state.lock_marker {
                    marker.record(false);
                }
                if state.trace {
                    diagnostic!("session unlocked");
                }
            }
            Window { id } => {
                if let Some(&key) = id.data::<WindowId>() {
                    let node = id.get_node(qh, ());
                    state.windows.insert(key, super::Window::new(id, node));
                    state.new_windows.push(wadi_engine::Window::new(key));
                }
            }
            Output { id } => {
                let layer = state.layer.as_ref().map(|l| l.get_output(&id, qh, ()));
                state.output_serial += 1;
                let key = OutputId(state.output_serial);
                let output = super::Output {
                    key,
                    proxy: id,
                    layer,
                    area: Rect {
                        x: 0,
                        y: 0,
                        width: 0,
                        height: 0,
                    },
                    usable: None,
                    changed: false,
                };
                state.input(Event::Change(Change::Connect(output.facts())));
                state.outputs.push(output);
            }
            Seat { id } => {
                let layer = state.layer.as_ref().map(|l| l.get_seat(&id, qh, ()));
                state.seats.push(super::Seat::new(id, layer));
            }
        }
    }
}

impl Dispatch<RiverWindowV1, WindowId> for State {
    fn event(
        state: &mut Self,
        _: &RiverWindowV1,
        event: river_window_v1::Event,
        id: &WindowId,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use river_window_v1::Event::*;
        match event {
            Closed => {
                if let Some(window) = state.windows.remove(id) {
                    if state.engine.live().window(*id).is_some() {
                        state.input(Event::Change(Change::Close(*id)));
                        state
                            .config
                            .observe(crate::config::Event::Close, Some((*id, &window.info)));
                    }
                    window.destroy();
                }
            }
            AppId { app_id } => {
                if let Some(window) = state.windows.get_mut(id) {
                    window.info.app_id = app_id;
                }
            }
            Title { title } => {
                if let Some(window) = state.windows.get_mut(id) {
                    window.info.title = title;
                }
            }
            Parent { parent } => {
                if let Some(window) = state.windows.get_mut(id) {
                    window.info.parent = parent.and_then(|p| p.data::<WindowId>().copied());
                    if let Some(mut facts) = state.engine.live().window(*id).copied() {
                        facts.parent = window.info.parent;
                        state.input(Event::Change(Change::Update(facts)));
                    }
                }
            }
            PointerMoveRequested { seat } => {
                state.drag_request = Some(pointer::Request {
                    seat,
                    id: *id,
                    kind: pointer::Kind::Move,
                })
            }
            PointerResizeRequested {
                seat,
                edges: wayland_client::WEnum::Value(edges),
            } => {
                state.drag_request = Some(pointer::Request {
                    seat,
                    id: *id,
                    kind: pointer::resize(edges),
                })
            }
            FullscreenRequested { .. }
                if state.engine.selected() == Some(*id)
                    || state.new_windows.last().is_some_and(|w| w.id == *id) =>
            {
                state.fullscreen = Some(*id);
                state.refresh = true;
            }
            ExitFullscreenRequested if state.fullscreen == Some(*id) => {
                state.fullscreen = None;
                state.refresh = true;
            }
            DimensionsHint {
                min_width,
                min_height,
                max_width,
                max_height,
            } => {
                let hints = SizeHints {
                    min_width,
                    min_height,
                    max_width,
                    max_height,
                    ..SizeHints::default()
                };
                if let Some(mut facts) = state.engine.live().window(*id).copied() {
                    facts.hints = hints;
                    state.input(Event::Change(Change::Update(facts)));
                } else if let Some(pending) =
                    state.new_windows.iter_mut().rev().find(|w| w.id == *id)
                {
                    pending.hints = hints;
                }
            }
            Dimensions { width, height } => {
                if let Some(window) = state.windows.get_mut(id) {
                    let actual = (width > 0 && height > 0).then_some((width, height));
                    state.redraw |= window.actual != actual;
                    window.actual = actual;
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<RiverOutputV1, ()> for State {
    fn event(
        state: &mut Self,
        proxy: &RiverOutputV1,
        event: river_output_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use river_output_v1::Event::*;
        let Some(i) = state.outputs.iter().position(|o| o.proxy == *proxy) else {
            return;
        };
        let output = &mut state.outputs[i];
        match event {
            Removed => {
                if state.engine.decisions().active() == Some(output.key) {
                    state.fullscreen = None;
                }
                let key = output.key;
                state.input(Event::Change(Change::Disconnect(key)));
                state.outputs.remove(i).destroy();
                return;
            }
            Position { x, y } => {
                output.area.x = x;
                output.area.y = y;
            }
            Dimensions { width, height } => {
                output.area.width = width;
                output.area.height = height;
            }
            _ => return,
        }
        output.changed = true;
    }
}

impl Dispatch<RiverLayerShellOutputV1, ()> for State {
    fn event(
        state: &mut Self,
        proxy: &RiverLayerShellOutputV1,
        event: river_layer_shell_output_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let river_layer_shell_output_v1::Event::NonExclusiveArea {
            x,
            y,
            width,
            height,
        } = event;
        if let Some(output) = state
            .outputs
            .iter_mut()
            .find(|o| o.layer.as_ref() == Some(proxy))
        {
            output.usable = Some(Rect {
                x,
                y,
                width,
                height,
            });
            output.changed = true;
        }
    }
}

impl Dispatch<RiverSeatV1, ()> for State {
    fn event(
        state: &mut Self,
        proxy: &RiverSeatV1,
        event: river_seat_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use river_seat_v1::Event::*;
        let Some(i) = state.seats.iter().position(|s| s.proxy == *proxy) else {
            return;
        };
        match event {
            Removed => state.seats.remove(i).destroy(),
            PointerEnter { window } => state.seats[i]
                .pointer
                .enter(window.data::<WindowId>().copied()),
            PointerLeave => state.seats[i].pointer.enter(None),
            PointerPosition { x, y } => state.seats[i].pointer.position(x, y),
            OpDelta { dx, dy } => {
                if let Some(drag) = state.drag.as_mut().filter(|d| d.request.seat == *proxy) {
                    drag.delta = Some((dx, dy));
                }
            }
            OpRelease => {
                if let Some(drag) = state.drag.as_mut().filter(|d| d.request.seat == *proxy) {
                    drag.released = true;
                }
            }
            WindowInteraction { window } => {
                if let Some(&id) = window.data::<WindowId>() {
                    state.pending.push_back(Action::Focus(id));
                    if state.seats[i].layer_focus == LayerFocus::NonExclusive {
                        state.seats[i].layer_focus = LayerFocus::None;
                    }
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<RiverLayerShellSeatV1, ()> for State {
    fn event(
        state: &mut Self,
        proxy: &RiverLayerShellSeatV1,
        event: river_layer_shell_seat_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use river_layer_shell_seat_v1::Event::*;
        if let Some(seat) = state
            .seats
            .iter_mut()
            .find(|s| s.layer.as_ref() == Some(proxy))
        {
            seat.layer_focus = match event {
                FocusExclusive => LayerFocus::Exclusive,
                FocusNonExclusive => LayerFocus::NonExclusive,
                FocusNone => LayerFocus::None,
            };
            seat.focused = None;
            if state.trace {
                diagnostic!("layer focus {:?}", seat.layer_focus);
            }
        }
    }
}

impl Dispatch<RiverXkbBindingV1, Key> for State {
    fn event(
        state: &mut Self,
        proxy: &RiverXkbBindingV1,
        event: river_xkb_binding_v1::Event,
        key: &Key,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use river_xkb_binding_v1::Event::*;
        match event {
            Pressed if proxy.is_alive() && !state.locked => {
                state.held = None;
                if *key == Key::RECOVERY {
                    state.recovery = state
                        .seats
                        .iter()
                        .find(|s| s.owns_recovery(proxy))
                        .map(|s| s.proxy.clone());
                    return;
                }
                let Some(action) = state.config.keys.get(key) else {
                    return;
                };
                if matches!(state.timing, KeyTiming::Ready) {
                    state.timing = KeyTiming::Pressed(Instant::now());
                }
                // v1 cannot report an intervening unbound key press.
                if proxy.version() >= 2
                    && state.config.repeat.interval.is_some()
                    && action.repeatable()
                {
                    state.held = Some(seat::HeldKey {
                        binding: proxy.clone(),
                        next: Instant::now() + state.config.repeat.delay,
                    });
                }
                state.pending.push_back(action.clone());
            }
            Released | StopRepeat if state.held.as_ref().is_some_and(|k| k.binding == *proxy) => {
                if state.trace {
                    diagnostic!("repeat stopped {event:?}");
                }
                state.held = None;
            }
            _ => {}
        }
    }
}

use river_pointer_binding_v1::RiverPointerBindingV1;
impl Dispatch<RiverPointerBindingV1, Key> for State {
    fn event(
        state: &mut Self,
        proxy: &RiverPointerBindingV1,
        event: river_pointer_binding_v1::Event,
        key: &Key,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if matches!(event, river_pointer_binding_v1::Event::Pressed)
            && !state.locked
            && let Some(seat) = state
                .seats
                .iter()
                .find(|s| s.buttons.get(key) == Some(proxy))
            && let Some(id) = seat.pointer.hovered
        {
            let kind = if state.config.mouse.move_window == Some(*key) {
                pointer::Kind::Move
            } else if state.config.mouse.resize == Some(*key) {
                use river_window_v1::Edges;
                pointer::resize(Edges::Bottom | Edges::Right)
            } else {
                return;
            };
            state.drag_request = Some(pointer::Request {
                seat: seat.proxy.clone(),
                id,
                kind,
            });
        }
    }
}
