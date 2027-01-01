//! The native scrolling policy. Its grouping and numbered workspaces stay here.
use super::*;
use crate::wm::{
    Change, Engine, Event, Home, Live, Past, Policy, Proposal, Target, View, state::Reader,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub layout: Options,
    pub column_widths: Vec<u16>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            layout: Options::default(),
            column_widths: vec![333, 500, 667, 1000],
        }
    }
}

/// Columns on an endless strip, in workspaces on every output.
///
/// ```
/// use wadi::desktop::{OutputId, Scrolling, Settings};
/// use wadi::layout::{Direction, Rect, WindowId};
/// use wadi::wm::{Change, Engine, Event, Output, Window};
/// let mut wm = Engine::new(Scrolling::default(), Settings::default());
/// let area = Rect { x: 0, y: 0, width: 800, height: 600 };
/// let output = Output { id: OutputId(1), area, usable: Some(area) };
/// let batch = wm.dispatch([
///     Event::Change(Change::Connect(output)),
///     Event::Change(Change::Open(Window::new(WindowId(1)))),
///     Event::Change(Change::Open(Window::new(WindowId(2)))),
///     Event::Navigate(Direction::Left),
/// ]).unwrap();
/// assert_eq!(batch.focus(), Some(WindowId(1)));
/// assert_eq!(wm.decisions().stack(), &[WindowId(2), WindowId(1)]);
/// ```
#[derive(Default, Clone)]
pub struct Scrolling {
    desktop: Desktop,
    drag: Option<Drag>,
    restore: Option<WindowId>,
}

impl Scrolling {
    /// Take over from any policy, even a failed one. Discard its private
    /// state, preserving every live fact. Call finish once to publish the
    /// fresh layout. If it fails, hand off without retrying.
    pub fn recover<P: Policy>(engine: Engine<P>, settings: Settings) -> Engine<Self> {
        let scrolling = Self {
            restore: engine.decisions().focus(),
            ..Self::default()
        };
        Engine::from_inventory(scrolling, settings, engine.into_inventory())
    }

    /// Selection during an ordered command batch, before seat authorization.
    pub fn selected(&self) -> Option<WindowId> {
        self.desktop.focused()
    }
    pub fn dragging(&self, id: WindowId) -> bool {
        self.drag
            .as_ref()
            .is_some_and(|drag| self.desktop.drag_valid(drag) && self.selected() == Some(id))
    }
    pub fn workspace(&self) -> u32 {
        self.desktop.number()
    }
}

impl Policy for Scrolling {
    type Command = Command;
    type Placement = Placement;
    type Settings = Settings;

    fn initialize(&mut self, live: &Live, past: &Past, _: &Settings) -> Result<(), &'static str> {
        for o in live.outputs() {
            self.desktop.connect(o.id);
        }
        let usable = live.outputs().iter().find(|o| o.usable.is_some());
        let active = past.active().or(usable.map(|o| o.id));
        let show = |desktop: &mut Desktop| {
            for o in live.outputs() {
                desktop.choose(o.id, past.shown_on(o.id).unwrap_or(1));
            }
            if let Some(id) = active {
                desktop.switch_output(id, OutputAction::Focus);
            }
        };
        show(&mut self.desktop);
        for w in live.windows() {
            let placed = match past.home(w.id) {
                Some(home) => self.desktop.settle(home, w.parent),
                None => {
                    let opened = self.desktop.open(w.id, w.parent, Placement::default());
                    // A dialog goes to its parent, but the next window does not.
                    show(&mut self.desktop);
                    opened
                }
            };
            if !placed {
                return Err("could not restore live window");
            }
        }
        let preferred = self
            .restore
            .take()
            .and_then(|id| live.window(id))
            .filter(|w| w.focusable);
        let newest = || {
            let mut windows = live.windows().iter().rev();
            windows.find(|w| w.focusable && self.desktop.has_here(w.id))
        };
        if let Some(id) = preferred.or_else(newest).map(|w| w.id) {
            self.desktop.focus(id);
        }
        Ok(())
    }

    fn update(
        &mut self,
        view: View<'_, Settings>,
        event: Event<Command, Placement>,
    ) -> Result<bool, &'static str> {
        let d = &mut self.desktop;
        let changed = match event {
            Event::OpenWith(w, placement) => {
                if !d.open(w.id, w.parent, placement) {
                    return Err("invalid opening placement");
                }
                true
            }
            Event::BeginDrag {
                sample,
                moving,
                kind,
                ..
            } => {
                let Some(Target::Placed(output, slot)) = view.previous.target(sample.id) else {
                    return Ok(false);
                };
                if self.drag.is_some()
                    || slot.work_area() != sample.work_area()
                    || slot.floating != sample.floating
                    || slot.width != sample.width
                    || slot.height != sample.height
                    || slot.border != sample.border
                    || view.live.output(output).is_none()
                {
                    return Ok(false);
                }
                let Some((drag, changed)) = d.begin_drag(sample, moving, kind) else {
                    return Ok(false);
                };
                self.drag = Some(drag);
                changed
            }
            Event::Drag { id, delta } => {
                let (Some(drag), Some(Target::Placed(output, slot)), Some(window)) = (
                    self.drag.as_mut(),
                    view.previous.target(id),
                    view.live.window(id),
                ) else {
                    return Ok(false);
                };
                d.drag_motion(
                    drag,
                    slot,
                    delta,
                    view.live.output(output).and_then(|o| o.usable),
                    window.hints,
                    view.settings.layout.border,
                )
            }
            Event::EndDrag(id) => {
                if self.drag.as_ref().is_some_and(|drag| drag.id == id) {
                    self.drag = None;
                }
                false
            }
            Event::Command(Command::ToggleFloating) if self.drag.is_some() => false,
            Event::Change(change) => match change {
                Change::Connect(o) => d.connect(o.id),
                Change::Output(_) => true,
                Change::Disconnect(id) => d.disconnect(id),
                Change::Open(w) => d.open(w.id, w.parent, Placement::default()),
                Change::Close(id) => d.close(id, view.old_window.and_then(|w| w.parent)),
                Change::Update(w) => {
                    let floating = matches!(view.previous.target(w.id), Some(Target::Placed(_, s)) if s.floating);
                    view.old_window.is_some_and(|old| {
                        old.focusable != w.focusable || (old.hints != w.hints && floating)
                    })
                }
            },
            Event::Focus(id) => d.focus(id),
            Event::Reveal(id) => d.reveal(id),
            Event::Maximize(..) | Event::Minimize(_) => false,
            Event::Workspace(output, number) => d.show(output, number),
            Event::Navigate(dir) => d.navigate(dir),
            Event::Command(command) => {
                let cached = if view.dirty {
                    None
                } else {
                    d.focused().and_then(|id| match view.previous.target(id) {
                        Some(Target::Placed(_, s)) => Some(s),
                        _ => None,
                    })
                };
                d.command(
                    command,
                    view.settings.layout,
                    &view.settings.column_widths,
                    view.live.outputs().iter().copied(),
                    |id| view.live.window(id).map(|w| w.hints).unwrap_or_default(),
                    cached,
                )
            }
        };
        Ok(changed)
    }

    fn propose(
        &mut self,
        view: View<'_, Settings>,
        out: &mut Proposal,
    ) -> Result<(), &'static str> {
        out.hide_rest = true;
        out.active = self.desktop.active_output();
        out.focus = self.desktop.focused().filter(|id| {
            out.active
                .and_then(|o| view.live.output(o)?.usable)
                .is_some()
                && view.live.window(*id).is_some_and(|w| w.focusable)
        });
        out.raise_focus = true;
        // A bar can do without the rest. The layout must never fail for it.
        let workspaces = self.desktop.workspaces().take(crate::wm::Workspace::LIMIT);
        for (output, number, shown) in workspaces {
            out.workspace(crate::wm::Workspace {
                output,
                number,
                name: String::new(),
                shown,
            });
        }
        for o in view.live.outputs() {
            if let Some(area) = o.usable {
                self.desktop.arrange_with_hints(
                    o.id,
                    area,
                    view.settings.layout,
                    |id| view.live.window(id).map(|w| w.hints).unwrap_or_default(),
                    |slot| out.target(Target::Placed(o.id, slot)),
                );
            }
        }
        Ok(())
    }

    fn homes(&self) -> Vec<Home> {
        self.desktop.homes().collect()
    }

    fn save(&self, out: &mut Vec<u8>) -> bool {
        self.desktop.save(out);
        true
    }

    fn restore(&mut self, state: &[u8], live: &Live, _: &Settings) -> Result<(), &'static str> {
        self.desktop = Desktop::read(&mut Reader::new(state), live).ok_or("invalid saved state")?;
        Ok(())
    }
}
