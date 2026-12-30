//! Layer reservations use committed state. Empty initial commits configure
//! a surface but do not reduce the usable area until a buffer arrives.
use super::{
    Host,
    outputs::{Outputs, Projection},
    render::Bounds as Pixels,
};
use wadi::desktop::OutputId;
type Bounds = smithay::utils::Rectangle<i32, smithay::utils::Logical>;
use smithay::{
    reexports::{
        wayland_protocols_wlr::layer_shell::v1::server::{
            zwlr_layer_shell_v1::ZwlrLayerShellV1 as Shell,
            zwlr_layer_surface_v1::{Request, ZwlrLayerSurfaceV1 as Role},
        },
        wayland_server::{
            Client, DataInit, Dispatch, DisplayHandle,
            backend::ClientId,
            delegate_dispatch, delegate_global_dispatch,
            protocol::{wl_output::WlOutput, wl_surface::WlSurface},
        },
    },
    utils::{Physical, Point},
    wayland::{
        compositor::with_states,
        shell::wlr_layer::{
            Anchor as A, ExclusiveZone as Zone, KeyboardInteractivity as Keys, Layer, LayerSurface,
            LayerSurfaceCachedState as State, Margins, WlrLayerShellGlobalData,
            WlrLayerShellHandler, WlrLayerShellState, WlrLayerSurfaceUserData,
        },
        shell::xdg::PopupSurface,
    },
};
use wadi::layout::Rect;

pub(super) struct Panel {
    pub head: OutputId,
    pub surface: LayerSurface,
    state: State,
    ready: bool,
    mapped: bool,
    /// Another number after every commit, never used by two panels.
    pub revision: u64,
    pub bounds: Bounds,
}

/// A panel or its popup as one frame shows it. Comparing two frames finds what changed,
/// also for a panel that moved or is gone.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Sheet {
    pub head: OutputId,
    surface: WlSurface,
    revision: u64,
    layer: Layer,
    start: Point<i32, Physical>,
    /// Empty for one that hides beyond the edge. It still waits for frames.
    pub pixels: Pixels,
}

impl Sheet {
    pub fn above(&self) -> bool {
        above(self.layer)
    }
}

/// Those that only one of two frames shows like this. Panels change their order
/// only through a commit, which gives the moved one another revision.
pub(super) fn altered<'a, T: PartialEq>(old: &'a [T], new: &'a [T]) -> impl Iterator<Item = &'a T> {
    let gone = old.iter().filter(|s| !new.contains(s));
    gone.chain(new.iter().filter(|s| !old.contains(s)))
}

fn above(layer: Layer) -> bool {
    matches!(layer, Layer::Overlay | Layer::Top)
}

/// Whether a commit asks for the same place and keyboard use as before.
fn same(a: &State, b: &State) -> bool {
    // Naming every field makes a new one fail to compile here.
    let parts = |s: &State| {
        let State {
            size,
            anchor,
            exclusive_zone,
            margin,
            keyboard_interactivity,
            layer,
        } = *s;
        let Margins {
            top,
            right,
            bottom,
            left,
        } = margin;
        let place = (size, anchor, exclusive_zone, [top, right, bottom, left]);
        (place, keyboard_interactivity, layer)
    };
    parts(a) == parts(b)
}
impl Panel {
    pub fn above(&self) -> bool {
        above(self.state.layer)
    }
    pub fn overlay(&self) -> bool {
        self.state.layer == Layer::Overlay
    }
    pub fn visible(&self) -> bool {
        self.mapped && self.surface.alive()
    }
    pub fn keyboard(&self) -> bool {
        self.state.keyboard_interactivity != Keys::None
    }
    /// Where its surface tree starts, and all that can show of it.
    pub fn place(&self, projection: Projection) -> (Point<i32, Physical>, Option<Pixels>) {
        let size = Bounds::from_size(self.bounds.size);
        let (start, content) = projection.surface(self.bounds.loc.into(), size);
        let shown = content.intersection(projection.pixels);
        (start, shown.filter(|r| !r.is_empty()))
    }
    fn sheet(&self, outputs: &Outputs) -> Option<Sheet> {
        let (start, pixels) = self.place(outputs.get(self.head)?.projection);
        Some(Sheet {
            head: self.head,
            surface: self.surface.wl_surface().clone(),
            revision: self.revision,
            layer: self.state.layer,
            start,
            pixels: pixels.unwrap_or_default(),
        })
    }
}
#[derive(Default)]
pub(super) struct Panels {
    pub items: Vec<Panel>,
    pub selected: Option<WlSurface>,
    /// What the last frame of each display shows.
    pub presented: Vec<Sheet>,
    revisions: u64,
}

fn axis(
    start: i32,
    length: i32,
    desired: i32,
    low: bool,
    high: bool,
    before: i32,
    after: i32,
) -> (i32, i32) {
    let left = start.saturating_add(if low { before } else { 0 });
    let right = start
        .saturating_add(length)
        .saturating_sub(if high { after } else { 0 });
    let space = right.saturating_sub(left).max(1);
    let size = if desired <= 0 {
        space
    } else {
        desired.min(space)
    };
    let offset = match (low, high) {
        (true, false) => 0,
        (false, true) => space - size,
        _ => (space - size) / 2,
    };
    (
        left.saturating_add(offset)
            .clamp(start.saturating_sub(length), start.saturating_add(length)),
        size.min(length.max(1)),
    )
}
fn reserve(area: &mut Rect, s: State) {
    let Zone::Exclusive(n) = s.exclusive_zone else {
        return;
    };
    let a = s.anchor;
    let m = s.margin;
    let horizontal = a.contains(A::LEFT) == a.contains(A::RIGHT);
    let vertical = a.contains(A::TOP) == a.contains(A::BOTTOM);
    let (origin, size, first, margin) = match (horizontal, vertical) {
        (true, false) => (
            &mut area.y,
            &mut area.height,
            a.contains(A::TOP),
            if a.contains(A::TOP) { m.top } else { m.bottom },
        ),
        (false, true) => (
            &mut area.x,
            &mut area.width,
            a.contains(A::LEFT),
            if a.contains(A::LEFT) { m.left } else { m.right },
        ),
        _ => return,
    };
    let amount = (n as i32).saturating_add(margin).clamp(0, *size);
    *size -= amount;
    if first {
        *origin += amount;
    }
}
impl Panels {
    fn active(&self) -> impl Iterator<Item = &Panel> {
        let panels = self.items.iter().rev();
        panels.filter(|p| p.visible() && p.keyboard())
    }
    /// The one that takes the keyboard from everything else.
    pub fn exclusive(&self) -> Option<&Panel> {
        self.active()
            .find(|p| p.above() && p.state.keyboard_interactivity == Keys::Exclusive)
    }
    pub fn focus(&self) -> Option<WlSurface> {
        let selected = |p: &&Panel| Some(p.surface.wl_surface()) == self.selected.as_ref();
        self.exclusive()
            .or_else(|| self.active().find(selected))
            .map(|p| p.surface.wl_surface().clone())
    }
    pub fn arrange(&mut self, head: OutputId, area: Rect) -> Option<Rect> {
        let mut usable = area;
        self.items.sort_by_key(|p| p.state.layer as u8);
        for exclusive in [true, false] {
            for p in self.items.iter_mut().rev().filter(|p| {
                p.head == head
                    && p.ready
                    && matches!(p.state.exclusive_zone, Zone::Exclusive(_)) == exclusive
            }) {
                let s = p.state;
                let r = if s.exclusive_zone == Zone::DontCare {
                    area
                } else {
                    usable
                };
                let a = s.anchor;
                let m = s.margin;
                let (x, w) = axis(
                    r.x,
                    r.width,
                    s.size.w,
                    a.contains(A::LEFT),
                    a.contains(A::RIGHT),
                    m.left,
                    m.right,
                );
                let (y, h) = axis(
                    r.y,
                    r.height,
                    s.size.h,
                    a.contains(A::TOP),
                    a.contains(A::BOTTOM),
                    m.top,
                    m.bottom,
                );
                p.bounds = Bounds::new((x, y).into(), (w, h).into());
                p.surface
                    .with_pending_state(|pending| pending.size = Some((w, h).into()));
                p.surface.send_pending_configure();
                if p.mapped {
                    reserve(&mut usable, s);
                }
            }
        }
        (usable.width > 0 && usable.height > 0).then_some(usable)
    }
}

impl Host {
    fn refresh_panels(&mut self) {
        self.report_outputs();
        self.dirty = true;
        self.sync_focus();
    }

    /// Only the content of a panel or of its subsurfaces changed.
    pub fn panel_content(&mut self, root: &WlSurface) -> bool {
        let panels = &mut self.panels;
        let mut items = panels.items.iter_mut();
        let Some(index) = items.position(|p| p.surface.wl_surface() == root) else {
            return false;
        };
        panels.revisions += 1;
        panels.items[index].revision = panels.revisions;
        // One behind a fullscreen window or a lock is drawn once it shows again.
        self.dirty |= self.screen.is_none() && self.panel_shown(&self.panels.items[index]);
        true
    }

    /// The panels and their popups that a frame shows now.
    pub fn sheets(&self) -> Vec<Sheet> {
        let panels = self.panels.items.iter().filter(|p| self.panel_shown(p));
        let popups = self.panel_popups().into_iter().map(|shown| Sheet {
            head: shown.head.id,
            surface: shown.popup.surface.wl_surface().clone(),
            revision: shown.popup.revision,
            // Above the windows, wherever the panel is.
            layer: Layer::Overlay,
            start: shown.start,
            pixels: shown.pixels.unwrap_or_default(),
        });
        let panels = panels.filter_map(|p| p.sheet(&self.outputs));
        panels.chain(popups).collect()
    }

    pub fn panel_commit(&mut self, root: &WlSurface, buffer: bool) -> bool {
        let Some(panel) = self
            .panels
            .items
            .iter_mut()
            .find(|p| p.surface.wl_surface() == root)
        else {
            return false;
        };
        if buffer && !panel.surface.ensure_configured() {
            return true;
        }
        panel.ready = buffer || !panel.mapped;
        if buffer {
            self.outputs.membership(root, Some(panel.head));
        } else if panel.mapped {
            self.outputs.membership(root, None);
            if self.panels.selected.as_ref() == Some(root) {
                self.panels.selected = None;
            }
        }
        let state = with_states(root, |s| *s.cached_state.get::<State>().current());
        if buffer && panel.mapped && same(&panel.state, &state) {
            return self.panel_content(root);
        }
        panel.mapped = buffer;
        self.panels.revisions += 1;
        panel.revision = self.panels.revisions;
        panel.state = state;
        if !panel.ready {
            with_states(root, |s| {
                use smithay::wayland::shell::wlr_layer::LayerSurfaceData;
                if let Some(data) = s.data_map.get::<LayerSurfaceData>()
                    && let Ok(mut role) = data.lock()
                {
                    role.initial_configure_sent = false;
                    role.configured = false;
                }
                let mut state = s.cached_state.get::<State>();
                *state.pending() = State {
                    layer: panel.state.layer,
                    ..Default::default()
                };
                *state.current() = *state.pending();
            });
        }
        self.refresh_panels();
        true
    }
}
impl WlrLayerShellHandler for Host {
    fn shell_state(&mut self) -> &mut WlrLayerShellState {
        &mut self.layer_shell
    }
    fn new_layer_surface(
        &mut self,
        surface: LayerSurface,
        output: Option<WlOutput>,
        _: Layer,
        _: String,
    ) {
        // An earlier panel of this surface may have left one, see `destroyed`.
        set_size(surface.wl_surface(), 0);
        // Without a wish, it opens where the user is.
        let active = self.engine.decisions().active();
        let Some(head) = output
            .is_none()
            .then(|| active.and_then(|id| self.outputs.get(id)))
            .flatten()
            .or_else(|| {
                let heads = &mut self.outputs.heads.iter();
                heads.find(|h| output.as_ref().is_none_or(|o| h.output.owns(o)))
            })
        else {
            surface.send_close();
            return;
        };
        super::scale::announce(surface.wl_surface(), head.projection.scale);
        self.panels.items.push(Panel {
            head: head.id,
            surface,
            state: State::default(),
            ready: false,
            mapped: false,
            revision: 0,
            bounds: Bounds::default(),
        });
    }
    fn new_popup(&mut self, _: LayerSurface, popup: PopupSurface) {
        self.adopt_popup(&popup);
    }
    fn layer_destroyed(&mut self, surface: LayerSurface) {
        self.panels.items.retain(|p| p.surface != surface);
        if self.panels.selected.as_ref() == Some(surface.wl_surface()) {
            self.panels.selected = None;
        }
        self.outputs.membership(surface.wl_surface(), None);
        self.forget_surface_pointer(surface.wl_surface());
        self.refresh_panels();
    }
}

/// The size that the next commit of a surface asks for.
fn set_size(surface: &WlSurface, side: i32) {
    with_states(surface, |states| {
        states.cached_state.get::<State>().pending().size = (side, side).into();
    });
}

delegate_dispatch!(Host: [Shell: ()] => WlrLayerShellState);
delegate_global_dispatch!(Host: [Shell: WlrLayerShellGlobalData] => WlrLayerShellState);
impl Dispatch<Role, WlrLayerSurfaceUserData> for Host {
    fn request(
        host: &mut Self,
        client: &Client,
        role: &Role,
        request: Request,
        data: &WlrLayerSurfaceUserData,
        display: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        <WlrLayerShellState as Dispatch<_, _, Self>>::request(
            host, client, role, request, data, display, init,
        );
    }
    fn destroyed(host: &mut Self, client: ClientId, role: &Role, data: &WlrLayerSurfaceUserData) {
        let mut panels = host.layer_shell.layer_surfaces();
        let panel = panels.find(|panel| panel.shell_surface() == role);
        <WlrLayerShellState as Dispatch<_, _, Self>>::destroyed(host, client, role, data);
        // Smithay 0.7.1 forgets the size here, but still refuses a commit without
        // one, and so disconnects a program that empties the surface afterwards.
        // Qt does that when a display is unplugged.
        if let Some(panel) = panel {
            set_size(panel.wl_surface(), 1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn altered_panels_leave_the_others_alone() {
        // The first closes, the third changes and a new one appears.
        let (old, new) = ([1, 2, 3], [2, 30, 4]);
        let found: Vec<_> = altered(&old, &new).copied().collect();
        assert_eq!(found, [1, 3, 30, 4]);
        assert_eq!(altered(&old, &[3, 1, 2]).count(), 0);
        assert_eq!(altered(&[], &old).count(), 3);
    }

    #[test]
    fn only_a_new_place_or_keyboard_use_arranges_panels() {
        let state = State::default();
        assert!(same(&state, &State::default()));
        let margin = Margins {
            left: 1,
            ..Default::default()
        };
        for other in [
            State {
                size: (0, 20).into(),
                ..state
            },
            State {
                anchor: A::TOP,
                ..state
            },
            State {
                exclusive_zone: Zone::Exclusive(4),
                ..state
            },
            State { margin, ..state },
            State {
                keyboard_interactivity: Keys::OnDemand,
                ..state
            },
            State {
                layer: Layer::Overlay,
                ..state
            },
        ] {
            assert!(!same(&state, &other));
        }
    }

    #[test]
    fn edges_include_margins_and_corners_do_not_reserve() {
        let mut area = Rect {
            x: 0,
            y: 0,
            width: 800,
            height: 600,
        };
        let mut s = State {
            anchor: A::LEFT | A::TOP,
            exclusive_zone: Zone::Exclusive(40),
            ..Default::default()
        };
        reserve(&mut area, s);
        assert_eq!(area.height, 600);
        s.anchor |= A::RIGHT;
        s.margin.top = 8;
        reserve(&mut area, s);
        assert_eq!((area.y, area.height), (48, 552));
        assert_eq!(axis(0, 800, 0, true, true, 8, 4), (8, 788));
    }
}
