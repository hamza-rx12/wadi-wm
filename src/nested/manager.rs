use super::{
    Host, Management,
    config::Fault,
    popup::Owner,
    wm::{Input as Event, Restart},
};
use smithay::{
    reexports::{
        wayland_protocols::xdg::shell::server::xdg_toplevel::State,
        wayland_server::protocol::wl_surface::WlSurface,
    },
    utils::SERIAL_COUNTER,
    wayland::{
        compositor::with_states,
        shell::xdg::{SurfaceCachedState, ToplevelSurface, XdgToplevelSurfaceData},
    },
};
use wadi::{
    desktop::OutputId,
    layout::{SizeHints, Slot, WindowId},
    wm::{Change, Target, Window},
};

pub(super) struct View {
    pub top: ToplevelSurface,
    /// Of the first frame, before any WM asked for another size.
    pub first: smithay::utils::Size<i32, smithay::utils::Logical>,
    pub head: Option<OutputId>,
    pub slot: Option<Slot>,
    pub motion: Option<wadi::layout::motion::Motion>,
    pub presented_index: Option<usize>,
    pub damaged: bool,
    /// Counts drawn changes of the content.
    pub revision: u64,
    pub fullscreen: bool,
    pub maximized: bool,
    pub minimized: bool,
    /// Of the last place, which a hidden window returns to.
    pub size: Option<(i32, i32)>,
}

impl Host {
    pub(super) fn id(&self, root: &WlSurface) -> Option<WindowId> {
        self.mapped
            .iter()
            .find_map(|(&id, v)| (v.top.wl_surface() == root).then_some(id))
    }
    pub(super) fn update_parent(&mut self, top: &ToplevelSurface) {
        self.windows.changed = true;
        let parent = top.parent().and_then(|root| self.id(&root));
        if parent.is_none() {
            set_parent(top, None);
        }
        if let Some(id) = self.id(top.wl_surface())
            && let Some(mut window) = self.engine.live().window(id).copied()
            && window.parent != parent
        {
            window.parent = parent;
            self.dispatch(Event::Change(Change::Update(window)));
        }
    }

    pub(super) fn committed(&mut self, top: ToplevelSurface) {
        let existing = self.id(top.wl_surface());
        let id = existing.unwrap_or_else(|| {
            self.next_id += 1;
            WindowId(self.next_id)
        });
        let mut window = Window::new(id);
        window.parent = top.parent().and_then(|root| self.id(&root));
        // Later sizes follow the WM, so only the first is the app's own.
        // An app that starts in fullscreen or maximized got it from Wadi.
        let size = self.mapped.get(&id).map_or_else(
            || {
                let told = top.with_pending_state(|s| {
                    s.states.contains(State::Fullscreen) || s.states.contains(State::Maximized)
                });
                let own = super::render::geometry(top.wl_surface()).size;
                if told { Default::default() } else { own }
            },
            |view| view.first,
        );
        window.hints = with_states(top.wl_surface(), |states| {
            let mut cached = states.cached_state.get::<SurfaceCachedState>();
            let s = cached.current();
            SizeHints {
                min_width: s.min_size.w,
                min_height: s.min_size.h,
                max_width: s.max_size.w,
                max_height: s.max_size.h,
                width: size.w,
                height: size.h,
            }
        });
        if let Some(view) = self.mapped.get_mut(&id) {
            view.damaged = true;
        }
        if existing.is_none() {
            let info = with_states(top.wl_surface(), |s| {
                let role = s.data_map.get::<XdgToplevelSurfaceData>()?.lock().ok()?;
                Some(crate::config::WindowInfo {
                    app_id: role.app_id.clone(),
                    title: role.title.clone(),
                    parent: window.parent,
                })
            })
            .unwrap_or_default();
            // It may have asked before its first frame.
            let asked = |state| top.with_pending_state(|s| s.states.contains(state));
            let fullscreen = asked(State::Fullscreen);
            let maximized = asked(State::Maximized);
            let full_size = self.full_size().filter(|_| maximized);
            self.mapped.insert(
                id,
                View {
                    top,
                    first: size,
                    fullscreen,
                    maximized,
                    minimized: false,
                    size: full_size,
                    head: None,
                    slot: None,
                    motion: None,
                    presented_index: None,
                    damaged: true,
                    revision: 0,
                },
            );
            self.windows.changed = true;
            self.dispatch(Event::Open(window, Box::new(info), maximized));
        } else if self.engine.live().window(id) != Some(&window) {
            self.dispatch(Event::Change(Change::Update(window)));
        }
    }
    pub(super) fn unmap(&mut self, root: &WlSurface) -> bool {
        let Some(id) = self.id(root) else {
            return false;
        };
        // Parent links are immediate, independent of the next buffer commit.
        // Rewrite them before a remap can reuse the same wl_surface.
        let parent = self
            .engine
            .live()
            .window(id)
            .and_then(|w| w.parent)
            .and_then(|id| self.mapped.get(&id))
            .map(|v| v.top.wl_surface().clone());
        let children: Vec<_> = self
            .shell
            .toplevel_surfaces()
            .iter()
            .filter(|top| top.parent().as_ref() == Some(root))
            .cloned()
            .collect();
        for child in children {
            set_parent(&child, parent.clone());
            self.update_parent(&child);
        }
        self.dismiss_owner(&Owner::Window(id));
        self.mapped.remove(&id);
        self.windows.changed = true;
        self.forget_pointer(id);
        self.outputs.membership(root, None);
        self.dispatch(Event::Change(Change::Close(id)));
        if self.engine.busy() {
            self.sync_focus();
        }
        self.dirty = true;
        true
    }
    pub(super) fn dispatch(&mut self, event: Event) {
        // A repeated action must not move on to a window that just appeared
        // or was just chosen in another way.
        if matches!(
            event,
            Event::Open(..)
                | Event::Focus(_)
                | Event::Reveal(_)
                | Event::Minimize(_)
                | Event::Workspace(..)
                | Event::BeginDrag { .. }
                | Event::Change(wadi::wm::Change::Close(_))
        ) {
            self.release_policy_hold();
        }
        #[cfg(feature = "nested-fixture")]
        {
            self.counts.dispatches += 1;
            trace_frame!(self, "dispatch");
        }
        let result = timed!(self, policy, self.engine.dispatch(event));
        self.apply_result(result);
    }

    pub(super) fn apply_result(&mut self, result: Result<bool, String>) {
        self.launch();
        self.answer();
        self.toggle_fullscreen();
        if self.engine.stop_requested {
            self.stop_asked();
            return;
        }
        match result {
            Ok(false) => return,
            Err(error) => {
                self.failed(&error);
                return;
            }
            Ok(true) => {}
        }
        self.apply_keyboard();
        self.apply_touchpad();
        self.apply_outputs();
        self.apply_title_bars();
        self.apply_abilities();
        trace_frame!(self, "decision");
        let decisions = self.engine.decisions();
        self.stack.clear();
        self.stack.extend_from_slice(decisions.stack());
        order_transients(&mut self.stack, self.engine.live());
        let now = std::time::Instant::now();
        for (&id, view) in &mut self.mapped {
            let target = decisions.target(id);
            let minimized = matches!(target, Some(Target::Minimized(_)));
            self.windows.changed |= view.minimized != minimized;
            view.minimized = minimized;
            let (head, slot) = match target {
                Some(Target::Placed(output, s)) if self.outputs.get(output).is_some() => {
                    (Some(output), Some(s))
                }
                _ => (None, None),
            };
            if view.head != head
                && let Some(head) = head.and_then(|id| self.outputs.get(id))
            {
                // Ahead of the new size, so the client paints only once.
                super::scale::announce(view.top.wl_surface(), head.projection.scale);
            }
            self.windows.changed |= view.head != head;
            view.head = head;
            let animate = self.engine.animation.enabled && !self.pointer.dragging(id);
            if !animate {
                view.motion = None;
            }
            if view.slot != slot {
                trace_frame!(self, "geometry {}", id.0);
                if animate {
                    // Interruption starts from the last successful swap.
                    let from = view
                        .presented_index
                        .and_then(|i| self.presented.get(i))
                        .filter(|p| p.slot.id == id)
                        .map(|p| p.slot)
                        .or(view.slot);
                    view.motion = from.zip(slot).and_then(|(from, to)| {
                        // A shadow also lies a quarter lower.
                        let reach = i32::from(self.engine.shadow.0) * 5 / 4;
                        wadi::layout::motion::Motion::start(
                            from,
                            to,
                            self.engine.animation,
                            now,
                            reach,
                        )
                    });
                }
                view.slot = slot;
                if let Some(s) = slot {
                    // A hidden window keeps the state it will return to.
                    self.windows.changed |= view.maximized != s.maximized;
                    view.maximized = s.maximized;
                    view.size = Some((s.width, s.height));
                    view.top.with_pending_state(|state| {
                        state.size = view.size.map(Into::into);
                        if s.maximized {
                            state.states.set(State::Maximized);
                        } else {
                            state.states.unset(State::Maximized);
                        }
                    });
                }
            }
        }
        self.validate_drag();
        self.settle_fullscreen();
        self.sync_focus();
        self.dirty = true;
    }

    /// The layout changes after this decision is complete.
    fn apply_outputs(&mut self) {
        if let Some(new) = self.engine.outputs.take()
            && new != self.outputs.scales
        {
            self.outputs.scales = new;
            self.outputs.rescale = true;
        }
    }

    pub(super) fn sync_focus(&mut self) {
        self.update_covers();
        if self.screen.is_some() {
            self.lock_focus();
            return;
        }
        self.close_panel_popups();
        let panel = self.panels.focus().filter(|_| self.active);
        // A menu of a panel has the keyboard like the panel itself.
        let busy = panel.is_some() || self.popups.panel_menu().is_some();
        let focus = self.engine.decisions().focus().filter(|id| {
            !busy
                && self.active
                && self.managed()
                && self
                    .mapped
                    .get(id)
                    .is_some_and(|view| view.slot.is_some() && view.top.alive())
        });
        for (&id, view) in &self.mapped {
            self.windows.changed |= view.top.with_pending_state(|s| {
                if Some(id) == focus {
                    s.states.set(State::Activated)
                } else {
                    s.states.unset(State::Activated)
                }
            });
            if let Some(_serial) = view.top.send_pending_configure() {
                self.activation.answered(id);
                trace_frame!(self, "configure {} {}", id.0, u32::from(_serial));
            }
        }
        let root = self
            .popup_focus(focus)
            .or(panel)
            .or_else(|| focus.map(|id| self.mapped[&id].top.wl_surface().clone()));
        if self.keyboard.current_focus() != root {
            trace_frame!(self, "focus");
            let serial = SERIAL_COUNTER.next_serial();
            self.clipboard.focus(root.as_ref(), serial);
            self.keyboard.clone().set_focus(self, root, serial);
        }
        self.update_constraint();
    }
    pub(super) fn managed(&self) -> bool {
        self.management == Management::Running
    }
    pub(super) fn failed(&mut self, reason: &str) {
        diagnostic!("wadi-nested: management failed: {reason}");
        // Its files loaded before it failed. Said later, that would hide why.
        let explained = self.apply_report();
        let next = self.engine.after_failure();
        if next != Some(Restart::Same) {
            self.watch.expect_fix();
        }
        match next {
            Some(restart) => {
                diagnostic!(
                    "wadi-nested: {}",
                    match restart {
                        Restart::Same => "restoring the window manager",
                        Restart::Defaults => "failed again, using default scrolling",
                    }
                );
                if restart == Restart::Defaults && !explained {
                    let text = format_args!("The window manager failed twice: {reason}");
                    self.show_fault(Some(&Fault::new(text)), true);
                }
                self.replace_manager(restart);
            }
            None => {
                diagnostic!("wadi-nested: stopped, press Super+Ctrl+Shift+Escape to retry");
                self.stop_manager();
                self.gave_up = true;
            }
        }
    }
    pub(super) fn replace_manager(&mut self, restart: Restart) {
        self.stop_manager();
        self.management = Management::Replacing(restart);
    }
    /// Someone asked for the end. In a console of its own that is the end of the
    /// session, because nothing else could close it. A window can be closed.
    pub(super) fn stop_asked(&mut self) {
        // A late reply must not open a locked console.
        self.stop |= self.owns_console && self.screen.is_none();
        self.stop_manager();
    }

    pub(super) fn stop_manager(&mut self) {
        self.gave_up = false;
        self.management = Management::Stopped;
        self.held = None;
        self.deferred.clear();
        if let Some(child) = self.engine.stop() {
            self.retired = Some(child);
            self.reap();
        }
        self.cancel_pointer();
        self.sync_focus();
        self.dirty = true;
    }

    fn launch(&mut self) {
        for argv in std::mem::take(&mut self.engine.launches) {
            // A slow reply can arrive after the screen locked.
            if self.screen.is_some() {
                diagnostic!("wadi-nested: not starting {:?} while locked", argv.first());
                continue;
            }
            self.start_asked(&argv);
        }
    }

    /// Once per session, from the first configuration that loads.
    pub(super) fn autostart(&mut self) {
        let Some(programs) = self.engine.autostart.take() else {
            return;
        };
        if !std::mem::replace(&mut self.autostarted, true) {
            for argv in &programs {
                self.start(argv);
            }
        }
    }

    pub(super) fn start(&mut self, argv: &[String]) -> Option<u32> {
        self.start_with(argv, None)
    }

    /// The user asked for it just now, so it may come forward.
    pub(super) fn start_asked(&mut self, argv: &[String]) -> Option<u32> {
        let token = self.screen.is_none().then(|| self.launch_token());
        self.start_with(argv, token)
    }

    fn start_with(&mut self, argv: &[String], token: Option<String>) -> Option<u32> {
        // Drivers can leave inheritable descriptors open. See ipc.rs.
        close_fds::set_fds_cloexec_threadsafe(3, &[]);
        let display = &self.display;
        let x11 = self.x11.name();
        let cursor = self.cursor.size().to_string();
        self.children.start(argv, |command| {
            // DISPLAY would open X11 programs on the outer desktop.
            command
                .env("WAYLAND_DISPLAY", display)
                .env("XCURSOR_SIZE", cursor)
                .env_remove("WAYLAND_SOCKET")
                .env_remove("DISPLAY")
                .env_remove("XDG_ACTIVATION_TOKEN")
                .env_remove("DESKTOP_STARTUP_ID");
            if let Some(token) = token {
                command.env("XDG_ACTIVATION_TOKEN", token);
            }
            if let Some(x11) = &x11 {
                command.env("DISPLAY", x11);
            }
        })
    }

    pub(super) fn reap(&mut self) {
        self.children.reap(false);
        self.reap_helper();
        self.panel.reap();
        self.reap_x11();
        if let Some(child) = &mut self.retired
            && matches!(child.try_wait(), Ok(Some(_)))
        {
            self.retired = None;
        }
    }
    pub(super) fn recover_manager(&mut self, embedded: bool, restart: Restart) {
        self.reap();
        if self.retired.is_some() {
            return;
        }
        // The next one reads the files anew, also after the defaults if one was
        // saved. A file that it cannot use must not reach the defaults later,
        // only because it was written twice.
        if restart == Restart::Same && self.watch.forget() {
            self.engine.leave_defaults();
        }
        self.management = Management::Running;
        // Displays may have changed while nobody could say which one is active.
        self.windows.changed = true;
        let result = self
            .engine
            .recover(embedded, restart)
            .map_err(|e| e.to_string());
        self.apply_result(result);
    }
}

fn set_parent(top: &ToplevelSurface, parent: Option<WlSurface>) {
    with_states(top.wl_surface(), |s| {
        if let Some(data) = s.data_map.get::<XdgToplevelSurfaceData>()
            && let Ok(mut role) = data.lock()
        {
            role.parent = parent;
        }
    });
}

// Keep the policy's selection and geometry. Only correct inversions where
// raising a parent would otherwise cover a dialog. Run once per decision.
fn order_transients(stack: &mut [WindowId], live: &wadi::wm::Live) {
    if !live.windows().iter().any(|w| w.parent.is_some()) {
        return;
    }
    for i in 0..stack.len() {
        // Smithay rejects cycles. Bound the walk independently of that check.
        for _ in 0..stack.len() - i {
            let Some(parent) = live.window(stack[i]).and_then(|w| w.parent) else {
                break;
            };
            let Some(offset) = stack[i + 1..].iter().position(|id| *id == parent) else {
                break;
            };
            stack[i..=i + 1 + offset].rotate_right(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn transient_stack_keeps_ancestors_below_children() {
        let mut inventory = wadi::wm::Inventory::default();
        for i in 1..=4 {
            let mut w = Window::new(WindowId(i));
            if i == 2 || i == 3 {
                w.parent = Some(WindowId(i - 1));
            }
            inventory.apply(Change::Open(w)).unwrap();
        }
        for order in [[3, 2, 1, 4], [1, 2, 3, 4], [2, 1, 3, 4], [3, 1, 2, 4]] {
            let mut stack = order.map(WindowId);
            order_transients(&mut stack, inventory.live());
            assert_eq!(stack, [1, 2, 3, 4].map(WindowId));
        }
    }
}
