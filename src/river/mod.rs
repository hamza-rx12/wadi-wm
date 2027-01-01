mod actions;
mod dispatch;
#[cfg(test)]
mod evaluation;
mod lock;
mod pointer;
mod protocol;
mod runtime;
mod scene;
mod seat;
mod window;

use crate::{config::Config, input::Action};
use protocol::{
    river_layer_shell_output_v1::RiverLayerShellOutputV1, river_layer_shell_v1::RiverLayerShellV1,
    river_output_v1::RiverOutputV1, river_window_manager_v1::RiverWindowManagerV1 as Manager,
    river_xkb_bindings_v1::RiverXkbBindingsV1,
};
use seat::Seat;
use std::collections::{BTreeMap, VecDeque};
use wadi::desktop::Placement;
use wadi_engine::{Change, Event, OutputId, Rect, SizeHints, WindowId};
use window::Window;

use std::{
    error::Error,
    io::{self, Write},
    path::Path,
    time::{Duration, Instant},
};
use wayland_client::{
    Connection, Dispatch, EventQueue, QueueHandle,
    globals::{GlobalList, GlobalListContents, registry_queue_init},
    protocol::wl_registry,
};

#[derive(Default)]
struct State {
    windows: BTreeMap<WindowId, Window>,
    // Announcements await the complete first metadata batch.
    new_windows: Vec<wadi_engine::Window>,
    outputs: Vec<Output>,
    seats: Vec<Seat>,
    engine: crate::active::Active,
    recovery: Option<protocol::river_seat_v1::RiverSeatV1>,
    output_serial: u64,
    default_output: Option<OutputId>,
    fullscreen: Option<WindowId>,
    scene: scene::Scene,
    keyboard_focus: Option<WindowId>,
    xkb: Option<RiverXkbBindingsV1>,
    layer: Option<RiverLayerShellV1>,
    pending: VecDeque<Action>,
    drag_request: Option<pointer::Request>,
    drag: Option<pointer::Drag>,
    config: Config,
    reload: bool,
    switch: Option<String>,
    replacement: Option<Config>,
    // Another reload can only be prepared after the next successful flush.
    retired: Option<Box<Config>>,
    launches: Vec<Vec<String>>,
    // Fullscreen and motion settings can change without a new policy decision.
    refresh: bool,
    redraw: bool,
    held: Option<seat::HeldKey>,
    motion_frame: Option<Instant>,
    manage_requested: bool,
    trace_motion_start: Option<Instant>,
    timing: KeyTiming,
    locked: bool,
    lock_marker: Option<lock::LockMarker>,
    stopping: bool,
    result: Option<Result<(), &'static str>>,
    trace: bool,
}

// Measure from the first bound press in a batch. Avoid writing any trace
// output between dispatch and queuing both finishes.
#[derive(Default)]
enum KeyTiming {
    #[default]
    Disabled,
    Starting,
    Ready,
    Pressed(Instant),
    Managed(Instant, Duration),
}

impl KeyTiming {
    fn manage_finished(&mut self, focus: Option<WindowId>) {
        match *self {
            // A render-only sequence can precede the first manage_start.
            Self::Starting => {
                diagnostic!("timing ready focus={focus:?}");
                *self = Self::Ready;
            }
            Self::Pressed(start) => *self = Self::Managed(start, start.elapsed()),
            _ => {}
        }
    }

    fn render_finished(&mut self, focus: Option<WindowId>) {
        if let Self::Managed(pressed, managed) = *self {
            let rendered = pressed.elapsed();
            diagnostic!(
                "key timing focus={focus:?} manage_ns={} render_ns={}",
                managed.as_nanos(),
                rendered.as_nanos()
            );
            *self = Self::Ready;
        }
    }
}

struct Output {
    key: OutputId,
    proxy: RiverOutputV1,
    layer: Option<RiverLayerShellOutputV1>,
    area: Rect,
    usable: Option<Rect>,
    changed: bool,
}

impl Output {
    fn facts(&self) -> wadi_engine::Output {
        wadi_engine::Output {
            id: self.key,
            area: self.area,
            usable: self.work_area(),
        }
    }

    fn work_area(&self) -> Option<Rect> {
        // A layer-shell hint must never extend a workspace onto a neighbor.
        self.area.intersection(self.usable.unwrap_or(self.area))
    }

    fn destroy(self) {
        if let Some(layer) = self.layer {
            layer.destroy();
        }
        self.proxy.destroy();
    }
}

impl State {
    fn input(&mut self, event: Event<crate::active::Action, Placement>) {
        if self.trace {
            diagnostic!("engine input");
        }
        if let Err(e) = self.engine.push(event)
            && e != wadi_engine::Error::Failed
        {
            diagnostic!("wadi: policy input failed: {e:?}");
        }
    }

    fn recover(&mut self) -> Result<(), wadi_engine::Error> {
        // Never run queued callbacks, close requests or old grab handlers
        // against the replacement. The new policy gets only live facts.
        self.cancel_pointer();
        self.pending.clear();
        self.held = None;
        self.fullscreen = None;
        self.replacement = None;
        let was_lua = matches!(self.engine, crate::active::Active::Lua(_));
        self.engine = std::mem::take(&mut self.engine).recover(&self.config);
        if self.config.floating.take().is_some() || was_lua {
            self.config
                .keys
                .retain(|_, action| !matches!(action, Action::Float(_) | Action::Lua(_)));
            for (key, action) in crate::input::defaults() {
                self.config.keys.entry(key).or_insert(action);
            }
            for seat in &mut self.seats {
                seat.refresh_bindings();
            }
        }
        self.engine.finish()?;
        diagnostic!("wadi: native scrolling recovered");
        Ok(())
    }

    fn manage(&mut self, manager: &Manager, qh: &QueueHandle<Self>) {
        self.manage_requested = false;
        let motion_frame = self.motion_frame.take();
        let before = self.engine.focus_before_actions();
        // Position, dimensions and reservations may all arrive together.
        for i in 0..self.outputs.len() {
            if std::mem::take(&mut self.outputs[i].changed) {
                self.input(Event::Change(Change::Output(self.outputs[i].facts())));
            }
        }
        self.place_new_windows();
        let manual = self.recovery.take().is_some_and(|seat| {
            !self.locked && !self.stopping && self.seats.iter().any(|s| s.proxy == seat)
        });
        let mut stable_layout = !self.engine.dirty()
            && !self.refresh
            && self.replacement.is_none()
            && self.drag.is_none()
            && self.drag_request.is_none()
            && !self.locked;
        self.pointer_entries(stable_layout);
        if !manual && !self.engine.failed() {
            self.repeat_if_due(stable_layout);
            let repeating = self.held.is_some() && !self.pending.is_empty();
            self.apply_actions();
            if repeating && !self.engine.dirty() && !self.refresh {
                // A direction or size has reached its limit. Stop waking up.
                self.held = None;
            }
            if !self.engine.failed() {
                self.pointer_input(motion_frame);
            }
        }

        // Complete the old batch with its own settings and callbacks. Only
        // the final accepted scene is submitted to River.
        let mut arrange = self.engine.dirty();
        if !manual && !self.engine.failed() {
            if self.trace && self.engine.dirty() {
                diagnostic!("policy proposal");
            }
            if let Err(e) = self.engine.finish() {
                diagnostic!("wadi: policy batch failed: {e:?}");
            }
        }
        if manual || self.engine.failed() {
            if self.stopping {
                manager.manage_finish();
                return;
            }
            if let Err(e) = self.recover() {
                diagnostic!("wadi: native recovery failed: {e:?}. Releasing manager role");
                self.stopping = true;
                manager.manage_finish();
                return;
            }
            stable_layout = false;
            arrange = true;
        }
        let reloaded = !self.stopping && self.replace_config();
        let focus = self.update_focus(qh, before, reloaded);
        if arrange || self.refresh {
            self.arrange(focus, stable_layout);
        }
        if self.trace {
            diagnostic!(
                "manage windows={} outputs={} seats={} focus={focus:?} output={:?} workspace={}",
                self.windows.len(),
                self.outputs.len(),
                self.seats.len(),
                self.engine.decisions().active(),
                self.engine.workspace()
            );
        }
        manager.manage_finish();
        self.timing.manage_finished(self.keyboard_focus);
    }

    fn place_new_windows(&mut self) {
        // River announces the object before its app ID, title and parent.
        // Apply each rule once using the complete first management batch.
        for i in 0..self.new_windows.len() {
            let mut facts = self.new_windows[i];
            let Some(window) = self.windows.get(&facts.id) else {
                continue;
            };
            facts.parent = window.info.parent;
            let placement = self.config.placement(&window.info);
            self.config
                .observe(crate::config::Event::Open, Some((facts.id, &window.info)));
            self.input(Event::OpenWith(facts, placement));
        }
        self.new_windows.clear();
    }

    fn pointer_entries(&mut self, stable_layout: bool) {
        for seat in &mut self.seats {
            if let Some(id) = seat.pointer.take_entry()
                && self.config.mouse.focus_follows_mouse
                && self.pending.is_empty()
                && stable_layout
                && self.fullscreen.is_none()
                && seat.layer_focus == seat::LayerFocus::None
            {
                self.pending.push_back(Action::Focus(id));
            }
        }
    }

    fn replace_config(&mut self) -> bool {
        let Some(config) = self.replacement.take() else {
            return false;
        };
        let (changed, old) = match self.engine.reload(&mut self.config, config) {
            Ok(result) => result,
            Err(e) => {
                diagnostic!("wadi: reload failed, keeping previous configuration: {e:?}");
                return false;
            }
        };
        for seat in &mut self.seats {
            seat.refresh_bindings();
        }
        if self.trace && changed {
            diagnostic!("policy proposal for replacement settings");
        }
        self.refresh |= changed || self.config.animation != old.animation;
        self.redraw |= self.config.focused_border != old.focused_border
            || self.config.inactive_border != old.inactive_border;
        if old.pending_observers() {
            self.retired = Some(Box::new(old));
        }
        diagnostic!("wadi: configuration reloaded{}", self.config.setup_note());
        true
    }

    fn update_focus(
        &mut self,
        qh: &QueueHandle<Self>,
        before: Option<WindowId>,
        reloaded: bool,
    ) -> Option<WindowId> {
        let active = self
            .outputs
            .iter()
            .find(|o| Some(o.key) == self.engine.decisions().active());
        if self.default_output != self.engine.decisions().active() {
            if let Some(layer) = active.and_then(|o| o.layer.as_ref()) {
                layer.set_default();
            }
            self.default_output = self.engine.decisions().active();
        }
        let focus = self.engine.decisions().focus();
        for seat in &mut self.seats {
            seat.manage(
                self.xkb.as_ref(),
                qh,
                &self.config,
                self.locked,
                focus.and_then(|id| self.windows.get(&id)),
                before != focus,
            );
        }
        // A panel can take keyboard focus while the workspace retains its selection.
        let keyboard_focus = self.seats.iter().find_map(|s| s.focused);
        let changed = self.keyboard_focus != keyboard_focus;
        if changed || (reloaded && keyboard_focus.is_some()) {
            self.redraw |= changed;
            self.keyboard_focus = keyboard_focus;
            self.config.observe(
                crate::config::Event::Focus,
                keyboard_focus.and_then(|id| self.windows.get(&id).map(|w| (id, &w.info))),
            );
        }
        focus
    }

    fn arrange(&mut self, focus: Option<WindowId>, stable_layout: bool) {
        self.redraw = true;
        if self.fullscreen != focus {
            self.fullscreen = None;
        }

        let decisions = self.engine.decisions();
        let fullscreen_output = self
            .outputs
            .iter()
            .find(|o| Some(o.key) == decisions.active())
            .map(|o| &o.proxy);
        let animation = (stable_layout && self.config.animation.enabled)
            .then(|| (Instant::now(), self.config.animation));
        let raises = self.scene.apply(decisions, |id, slot| {
            if let Some(window) = self.windows.get_mut(&id) {
                let output = fullscreen_output.filter(|_| self.fullscreen == Some(id));
                window.arrange(slot, output, animation, self.trace);
            }
        });
        for id in raises {
            if let Some(window) = self.windows.get(id) {
                window.raise();
            }
        }
        self.refresh = false;
    }

    fn render(&mut self, manager: &Manager) {
        // River requires a finish even for a key release or metadata-only
        // update. Skip the frame calculation when presentation is unchanged.
        let redraw = self.redraw;
        if redraw {
            self.present();
        }
        manager.render_finish();
        self.timing.render_finished(self.keyboard_focus);
        if self.trace {
            diagnostic!("render finished redraw={redraw}");
        }
    }

    fn present(&mut self) {
        let focus = self.keyboard_focus;
        let now = Instant::now();
        let mut moving = false;
        for (id, window) in &mut self.windows {
            if self.locked {
                window.motion = None;
            }
            let color = if Some(*id) == focus {
                self.config.focused_border
            } else {
                self.config.inactive_border
            };
            window.render(color, self.trace, now);
            moving |= window.motion.is_some();
        }
        self.redraw = moving;
        self.motion_frame = moving.then_some(now);
        if self.trace {
            if moving {
                let start = *self.trace_motion_start.get_or_insert(now);
                diagnostic!("motion frame {}us", now.duration_since(start).as_micros());
            } else if let Some(start) = self.trace_motion_start.take() {
                diagnostic!("motion settled {}us", now.duration_since(start).as_micros());
            }
        }
    }

    fn finish(&mut self, manager: &Manager) {
        for seat in self.seats.drain(..) {
            seat.destroy();
        }
        for window in std::mem::take(&mut self.windows).into_values() {
            window.destroy();
        }
        for output in self.outputs.drain(..) {
            output.destroy();
        }
        if let Some(xkb) = self.xkb.take() {
            xkb.destroy();
        }
        if let Some(layer) = self.layer.take() {
            layer.destroy();
        }
        manager.destroy();
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        // Outputs and seats arrive on the manager, not this registry.
    }
}

fn check_version(version: Option<u32>) -> Result<(), &'static str> {
    match version {
        None => {
            Err("no river_window_manager_v1. Run inside modern River and check WAYLAND_DISPLAY")
        }
        Some(0..=2) => Err("need river_window_manager_v1 v3 or newer for content clipping"),
        Some(_) => Ok(()),
    }
}

fn discover(probe: bool) -> Result<(GlobalList, EventQueue<State>), Box<dyn Error>> {
    let conn = Connection::connect_to_env().map_err(|e| {
        format!("connecting to Wayland (check WAYLAND_DISPLAY and XDG_RUNTIME_DIR): {e}")
    })?;
    let (globals, queue) = registry_queue_init::<State>(&conn)?;
    let version = globals.contents().with_list(|list| -> io::Result<_> {
        let mut version = None;
        for global in list {
            if probe && global.interface.starts_with("river_") {
                writeln!(
                    io::stdout().lock(),
                    "{} v{}",
                    global.interface,
                    global.version
                )?;
            }
            if global.interface == "river_window_manager_v1" {
                version = Some(global.version);
            }
        }
        Ok(version)
    })?;
    check_version(version)?;
    Ok((globals, queue))
}

pub fn probe() -> Result<(), Box<dyn Error>> {
    discover(true)?;
    Ok(())
}

/// River owns its outputs, and the keymap and typing repeat of its seats.
fn explain_host_settings(config: &Config) {
    if config.keyboard != crate::config::Keyboard::default() {
        diagnostic!(
            "wadi: keyboard layout, variant, model, options and typing repeat apply only to Wadi's own compositor. Configure them in River"
        );
    }
    if config.touchpad != Default::default() || config.keys.keys().any(|key| key.is_swipe()) {
        diagnostic!(
            "wadi: touchpad settings and swipes apply only to Wadi's own compositor. Configure touchpads in River"
        );
    }
    if !config.autostart.is_empty() {
        diagnostic!(
            "wadi: autostart applies only to Wadi's own compositor. Start programs from River's init file"
        );
    }
    if config.idle != Default::default() {
        diagnostic!(
            "wadi: idle settings and the lock screen apply only to Wadi's own compositor. On River, use a program such as swayidle"
        );
    }
    if !config.presses.is_empty() {
        diagnostic!(
            "wadi: the binding options repeating and locked apply only to Wadi's own compositor"
        );
    }
    if !config.outputs.is_empty() {
        diagnostic!(
            "wadi: output settings apply only to Wadi's own compositor. On River, use a program such as kanshi or wlr-randr"
        );
    }
}

pub fn run(file: Option<&Path>) -> Result<(), Box<dyn Error>> {
    let mut config = match Config::load(file) {
        Ok(config) => config,
        Err(error) if file.is_some() => return Err(error.into()),
        Err(error) => {
            diagnostic!("wadi: using defaults. {error}");
            Config::default()
        }
    };
    explain_host_settings(&config);
    let (globals, mut queue) = discover(false)?;
    let qh = queue.handle();
    let manager: Manager = globals.bind(&qh, 3..=6, ())?;
    let lock_marker = match lock::LockMarker::new(&queue) {
        Ok(marker) => Some(marker),
        Err(e) => {
            diagnostic!("wadi: cannot remember a session lock across restarts: {e}");
            None
        }
    };
    let trace = std::env::var_os("WADI_TRACE");
    let mut state = State {
        engine: crate::active::Active::new(&mut config),
        config,
        locked: lock_marker.as_ref().is_some_and(lock::LockMarker::present),
        lock_marker,
        xkb: globals.bind(&qh, 1..=3, ()).ok(),
        layer: globals.bind(&qh, 1..=1, ()).ok(),
        trace: trace.as_deref().is_some_and(|value| value == "1"),
        timing: if trace.is_some_and(|value| value == "timing") {
            KeyTiming::Starting
        } else {
            KeyTiming::Disabled
        },
        ..State::default()
    };
    if state.locked {
        diagnostic!("wadi: prior session lock recorded, waiting for River to report unlock");
    }
    if state.xkb.is_none() {
        diagnostic!("wadi: river_xkb_bindings_v1 missing, keyboard shortcuts unavailable");
    }
    if state.layer.is_none() {
        diagnostic!("wadi: river_layer_shell_v1 missing, panel reservations unavailable");
    }
    runtime::drive(&mut queue, &manager, &mut state, file)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn requires_clipping_but_accepts_newer_servers() {
        assert!(check_version(None).is_err());
        assert!(check_version(Some(2)).is_err());
        assert!(check_version(Some(3)).is_ok());
        assert!(check_version(Some(7)).is_ok());
    }
}
