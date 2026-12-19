mod dispatch;
mod protocol;
mod runtime;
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
use wadi::layout::{Rect, WindowId, Workspace};
use window::Window;

use std::error::Error;
use wayland_client::{
    Connection, Dispatch, QueueHandle,
    globals::{GlobalListContents, registry_queue_init},
    protocol::wl_registry,
};

#[derive(Default)]
struct State {
    windows: BTreeMap<WindowId, Window>,
    outputs: Vec<Output>,
    seats: Vec<Seat>,
    workspace: Workspace,
    fullscreen: Option<WindowId>,
    xkb: Option<RiverXkbBindingsV1>,
    layer: Option<RiverLayerShellV1>,
    pending: VecDeque<Action>,
    config: Config,
    reload: bool,
    replacement: Option<Config>,
    launches: Vec<Vec<String>>,
    dirty: bool,
    locked: bool,
    stopping: bool,
    result: Option<Result<(), &'static str>>,
    trace: bool,
}

struct Output {
    proxy: RiverOutputV1,
    layer: Option<RiverLayerShellOutputV1>,
    area: Rect,
    usable: Option<Rect>,
}

impl Output {
    fn destroy(self) {
        if let Some(layer) = self.layer {
            layer.destroy();
        }
        self.proxy.destroy();
    }
}

impl State {
    fn manage(&mut self, manager: &Manager, qh: &QueueHandle<Self>) {
        let before = self.workspace.focused();
        while let Some(action) = self.pending.pop_front() {
            if self.locked || self.stopping {
                self.pending.clear();
                break;
            }
            if self.trace {
                eprintln!("action {action:?}");
            }
            self.dirty |= match action {
                Action::Focus(id) => self.workspace.focus(id),
                Action::Navigate(dir) => self.workspace.navigate(dir),
                Action::Shift(dir) => self.workspace.shift(dir),
                Action::Stack => self.workspace.stack_left(),
                Action::Split => self.workspace.split_right(),
                Action::Fullscreen => {
                    self.fullscreen = if self.fullscreen.is_none() {
                        self.workspace.focused()
                    } else {
                        None
                    };
                    true
                }
                Action::Close => {
                    if let Some(window) = self
                        .workspace
                        .focused()
                        .and_then(|id| self.windows.get(&id))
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
        // Finish the old batch before replacing callback indices and bindings.
        if let Some(config) = self.replacement.take() {
            for seat in &mut self.seats {
                seat.clear_bindings();
            }
            self.config = config;
            self.dirty = true;
            eprintln!("wadi: configuration reloaded");
        }
        let area = self
            .outputs
            .first()
            .map(|o| o.usable.unwrap_or(o.area))
            .filter(|r| r.width > 0 && r.height > 0);
        let focus = self.workspace.focused().filter(|_| area.is_some());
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
        if self.dirty {
            if self.fullscreen != focus {
                self.fullscreen = None;
            }
            for (id, window) in &mut self.windows {
                let target = self
                    .outputs
                    .first()
                    .filter(|_| self.fullscreen == Some(*id));
                window.set_fullscreen(target.map(|o| &o.proxy));
                window.slot = None;
            }
            if let Some(area) = area {
                self.workspace.arrange(area, self.config.layout, |slot| {
                    if let Some(window) = self.windows.get_mut(&slot.id) {
                        window.propose(slot);
                    }
                });
            }
            self.dirty = false;
        }
        if self.trace {
            eprintln!(
                "manage windows={} outputs={} seats={} focus={focus:?}",
                self.windows.len(),
                self.outputs.len(),
                self.seats.len()
            );
        }
        manager.manage_finish();
    }

    fn render(&mut self, manager: &Manager) {
        let focus = self.workspace.focused();
        for (id, window) in &mut self.windows {
            window.render(Some(*id) == focus, self.trace);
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
