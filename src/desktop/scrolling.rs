//! The native scrolling policy. Its grouping and numbered workspaces stay here.
use super::*;
use crate::wm::{Change, Event, Live, Policy, Proposal, Target, View};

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

#[derive(Default)]
pub struct Scrolling {
    desktop: Desktop,
}

impl Scrolling {
    pub fn workspace(&self) -> u32 {
        self.desktop.number()
    }
}

impl Policy for Scrolling {
    type Command = Command;
    type Settings = Settings;

    fn initialize(&mut self, live: &Live, _: &Settings) -> Result<(), &'static str> {
        for o in live.outputs() {
            self.desktop.connect(o.id);
        }
        for w in live.windows() {
            self.desktop.open(w.id, w.parent, Placement::default());
        }
        Ok(())
    }

    fn update(
        &mut self,
        view: View<'_, Settings>,
        event: Event<Command>,
    ) -> Result<bool, &'static str> {
        let d = &mut self.desktop;
        let changed = match event {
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
}
