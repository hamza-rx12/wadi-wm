mod dispatch;
mod pointer;
mod protocol;
mod runtime;
mod seat;
mod window;

use crate::{
    config::Config,
    input::{Action, Axis},
};
use protocol::{
    river_layer_shell_output_v1::RiverLayerShellOutputV1, river_layer_shell_v1::RiverLayerShellV1,
    river_output_v1::RiverOutputV1, river_window_manager_v1::RiverWindowManagerV1 as Manager,
    river_xkb_bindings_v1::RiverXkbBindingsV1,
};
use seat::Seat;
use std::collections::{BTreeMap, VecDeque};
use wadi::{
    desktop::{Desktop, OutputId},
    layout::{Rect, Size, WindowId},
};
use window::Window;

use std::{
    error::Error,
    time::{Duration, Instant},
};
use wayland_client::{
    Connection, Dispatch, QueueHandle,
    globals::{GlobalListContents, registry_queue_init},
    protocol::wl_registry,
};

#[derive(Default)]
struct State {
    windows: BTreeMap<WindowId, Window>,
    new_windows: Vec<WindowId>,
    outputs: Vec<Output>,
    seats: Vec<Seat>,
    desktop: Desktop,
    output_serial: u64,
    default_output: Option<OutputId>,
    fullscreen: Option<WindowId>,
    raised: Option<WindowId>,
    keyboard_focus: Option<WindowId>,
    xkb: Option<RiverXkbBindingsV1>,
    layer: Option<RiverLayerShellV1>,
    pending: VecDeque<Action>,
    drag_request: Option<pointer::Request>,
    drag: Option<pointer::Drag>,
    config: Config,
    reload: bool,
    replacement: Option<Config>,
    launches: Vec<Vec<String>>,
    dirty: bool,
    deadline: Option<Instant>,
    trace_motion_start: Option<Instant>,
    locked: bool,
    stopping: bool,
    result: Option<Result<(), &'static str>>,
    trace: bool,
}

struct Output {
    key: OutputId,
    proxy: RiverOutputV1,
    layer: Option<RiverLayerShellOutputV1>,
    area: Rect,
    usable: Option<Rect>,
}

impl Output {
    fn work_area(&self) -> Option<Rect> {
        let area = self.usable.unwrap_or(self.area);
        (area.width > 0 && area.height > 0).then_some(area)
    }

    fn destroy(self) {
        if let Some(layer) = self.layer {
            layer.destroy();
        }
        self.proxy.destroy();
    }
}

impl State {
    fn set_size(&mut self, axis: Axis, size: Size) -> bool {
        match axis {
            Axis::Horizontal => self.desktop.set_width(Some(size)),
            Axis::Vertical => self.desktop.set_height(Some(size)),
        }
    }

    fn resize(&mut self, axis: Axis, delta: i32) -> bool {
        let Some(slot) = self
            .desktop
            .focused()
            .and_then(|id| self.windows.get(&id))
            .and_then(|w| w.slot)
        else {
            return false;
        };
        let current = match axis {
            Axis::Horizontal => slot.width,
            Axis::Vertical => slot.height,
        } + 2 * slot.border;
        self.set_size(axis, Size::Pixels(current.saturating_add(delta).max(32)))
    }

    fn shift(&mut self, dir: wadi::layout::Direction) -> bool {
        use wadi::layout::Direction::*;
        let Some(rect) = self
            .desktop
            .focused()
            .and_then(|id| self.windows.get(&id))
            .and_then(|w| w.slot)
            .filter(|slot| slot.floating)
            .and_then(|s| s.local_rect())
        else {
            return self.desktop.shift(dir);
        };
        let (dx, dy) = match dir {
            Left => (-32, 0),
            Right => (32, 0),
            Up => (0, -32),
            Down => (0, 32),
        };
        self.desktop
            .set_position(rect.x.saturating_add(dx), rect.y.saturating_add(dy))
    }

    fn apply_actions(&mut self) {
        while let Some(action) = self.pending.pop_front() {
            if self.locked || self.stopping {
                self.pending.clear();
                break;
            }
            if self.trace {
                eprintln!("action {action:?}");
            }
            self.dirty |= match action {
                Action::Focus(id) => self.desktop.focus(id),
                Action::Navigate(dir) => self.desktop.navigate(dir),
                Action::Shift(dir) => self.shift(dir),
                Action::Stack => self.desktop.stack_left(),
                Action::Split => self.desktop.split_right(),
                Action::Workspace { number, carry } => self.desktop.select(number, carry),
                Action::CycleWorkspace { forward } => self.desktop.cycle_workspace(forward),
                Action::NextOutput { carry } => self.desktop.next_output(carry),
                Action::TransferWorkspace => self.desktop.transfer_workspace(),
                Action::Resize(axis, delta) => self.resize(axis, delta),
                Action::SetSize(axis, size) => self.set_size(axis, size),
                Action::ResetSize => self.desktop.set_width(None) | self.desktop.set_height(None),
                Action::ToggleFloating => self.drag.is_none() && self.desktop.toggle_floating(),
                Action::SwitchLayer => self.desktop.switch_layer(),
                Action::Fullscreen => {
                    self.fullscreen = if self.fullscreen.is_none() {
                        self.desktop.focused()
                    } else {
                        None
                    };
                    true
                }
                Action::Close => {
                    if let Some(window) =
                        self.desktop.focused().and_then(|id| self.windows.get(&id))
                    {
                        window.proxy.close();
                    }
                    false
                }
                Action::Reload => {
                    self.reload = true;
                    false
                }
                Action::Callback(i) => {
                    match self.config.callback(i) {
                        Ok(actions) => {
                            for command in actions.into_iter().rev() {
                                self.pending.push_front(command);
                            }
                        }
                        Err(e) => eprintln!("wadi: callback failed: {e}"),
                    }
                    false
                }
                Action::Spawn(argv) => {
                    self.launches.push(argv);
                    false
                }
                Action::Stop => {
                    self.stopping = true;
                    false
                }
            };
        }
    }

    fn manage(&mut self, manager: &Manager, qh: &QueueHandle<Self>) {
        self.deadline = None;
        let before = self.desktop.focused();
        // River announces the object before its app ID, title and parent.
        // Apply each rule once using the complete first management batch.
        for id in self.new_windows.drain(..) {
            if let Some(window) = self.windows.get(&id) {
                let placement = self.config.placement(&window.info);
                if self.desktop.open(id, window.info.parent, placement) {
                    self.dirty = true;
                    self.config
                        .observe(crate::config::Event::Open, Some((id, &window.info)));
                }
            }
        }
        let animate = !self.dirty
            && self.replacement.is_none()
            && self.drag.is_none()
            && self.drag_request.is_none()
            && !self.locked;
        self.apply_actions();
        self.pointer_input();
        // Finish the old batch before replacing callback indices and bindings.
        if let Some(config) = self.replacement.take() {
            for seat in &mut self.seats {
                seat.clear_bindings();
            }
            self.config = config;
            self.keyboard_focus = None;
            self.dirty = true;
            eprintln!("wadi: configuration reloaded");
        }
        let active = self
            .outputs
            .iter()
            .find(|o| Some(o.key) == self.desktop.active_output());
        if self.default_output != self.desktop.active_output() {
            if let Some(layer) = active.and_then(|o| o.layer.as_ref()) {
                layer.set_default();
            }
            self.default_output = self.desktop.active_output();
        }
        let focus = self
            .desktop
            .focused()
            .filter(|_| active.and_then(Output::work_area).is_some());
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
        if self.keyboard_focus != keyboard_focus {
            self.keyboard_focus = keyboard_focus;
            self.config.observe(
                crate::config::Event::Focus,
                keyboard_focus.and_then(|id| self.windows.get(&id).map(|w| (id, &w.info))),
            );
        }
        if self.dirty {
            if self.fullscreen != focus {
                self.fullscreen = None;
            }

            for output in &self.outputs {
                if let Some(area) = output.work_area() {
                    self.desktop
                        .arrange(output.key, area, self.config.layout, |slot| {
                            if let Some(window) = self.windows.get_mut(&slot.id) {
                                window.next = Some(slot);
                            }
                        });
                }
            }
            let animation = (animate && self.config.animation.enabled)
                .then(|| (Instant::now(), self.config.animation));
            for (id, window) in &mut self.windows {
                let output = active
                    .filter(|_| self.fullscreen == Some(*id))
                    .map(|o| &o.proxy);
                window.arrange(output, animation, self.trace);
            }
            if focus != self.raised {
                if let Some(window) = focus.and_then(|id| self.windows.get(&id)) {
                    window.raise();
                }
                self.raised = focus;
            }
            self.dirty = false;
        }
        if self.trace {
            eprintln!(
                "manage windows={} outputs={} seats={} focus={focus:?} output={:?} workspace={}",
                self.windows.len(),
                self.outputs.len(),
                self.seats.len(),
                self.desktop.active_output(),
                self.desktop.number()
            );
        }
        manager.manage_finish();
    }

    fn render(&mut self, manager: &Manager) {
        let focus = self.keyboard_focus;
        let now = Instant::now();
        let mut moving = false;
        for (id, window) in &mut self.windows {
            if self.locked {
                window.motion = None;
            }
            window.render(Some(*id) == focus, self.trace, now);
            moving |= window.motion.is_some();
        }
        self.deadline = moving.then(|| now + Duration::from_nanos(16_666_667));
        if self.trace {
            if moving {
                let start = *self.trace_motion_start.get_or_insert(now);
                eprintln!("motion frame {}us", now.duration_since(start).as_micros());
            } else if let Some(start) = self.trace_motion_start.take() {
                eprintln!("motion settled {}us", now.duration_since(start).as_micros());
            }
        }
        manager.render_finish();
        if self.trace {
            eprintln!("render finished");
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

pub fn run(probe: bool) -> Result<(), Box<dyn Error>> {
    let conn = Connection::connect_to_env().map_err(|e| {
        format!("connecting to Wayland (check WAYLAND_DISPLAY and XDG_RUNTIME_DIR): {e}")
    })?;
    let (globals, mut queue) = registry_queue_init::<State>(&conn)?;
    let version = globals.contents().with_list(|list| {
        let mut version = None;
        for global in list {
            if probe && global.interface.starts_with("river_") {
                println!("{} v{}", global.interface, global.version);
            }
            if global.interface == "river_window_manager_v1" {
                version = Some(global.version);
            }
        }
        version
    });
    check_version(version)?;
    if probe {
        return Ok(());
    }
    let config = Config::load().unwrap_or_else(|e| {
        eprintln!("wadi: {e}. Using defaults");
        Config::default()
    });
    let qh = queue.handle();
    let manager: Manager = globals.bind(&qh, 3..=6, ())?;
    let mut state = State {
        config,
        xkb: globals.bind(&qh, 1..=3, ()).ok(),
        layer: globals.bind(&qh, 1..=1, ()).ok(),
        trace: std::env::var_os("WADI_TRACE").is_some(),
        ..State::default()
    };
    if state.xkb.is_none() {
        eprintln!("wadi: river_xkb_bindings_v1 missing, keyboard shortcuts unavailable");
    }
    if state.layer.is_none() {
        eprintln!("wadi: river_layer_shell_v1 missing, panel reservations unavailable");
    }
    runtime::drive(&mut queue, &manager, &mut state)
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
