//! Layer reservations use committed state. Empty initial commits configure
//! a surface but do not reduce the usable area until a buffer arrives.
use super::Host;
use wadi::desktop::OutputId;
type Bounds = smithay::utils::Rectangle<i32, smithay::utils::Logical>;
use smithay::{
    delegate_layer_shell,
    reexports::wayland_server::protocol::{wl_output::WlOutput, wl_surface::WlSurface},
    wayland::{
        compositor::with_states,
        shell::wlr_layer::{
            Anchor as A, ExclusiveZone as Zone, KeyboardInteractivity as Keys, Layer, LayerSurface,
            LayerSurfaceCachedState as State, WlrLayerShellHandler, WlrLayerShellState,
        },
    },
};
use wadi::layout::Rect;

pub(super) struct Panel {
    pub head: OutputId,
    pub surface: LayerSurface,
    state: State,
    ready: bool,
    mapped: bool,
    /// Counts drawn changes of the content.
    pub revision: u64,
    pub bounds: Bounds,
}
impl Panel {
    pub fn above(&self) -> bool {
        matches!(self.state.layer, Layer::Overlay | Layer::Top)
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
}
#[derive(Default)]
pub(super) struct Panels {
    pub items: Vec<Panel>,
    pub selected: Option<WlSurface>,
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
    pub fn focus(&self) -> Option<WlSurface> {
        let active = || {
            self.items
                .iter()
                .rev()
                .filter(|p| p.visible() && p.keyboard())
        };
        active()
            .find(|p| p.above() && p.state.keyboard_interactivity == Keys::Exclusive)
            .or_else(|| active().find(|p| Some(p.surface.wl_surface()) == self.selected.as_ref()))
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
        self.frames.full = true;
        self.dirty = true;
        self.sync_focus();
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
        panel.mapped = buffer;
        panel.revision += 1;
        panel.state = with_states(root, |s| *s.cached_state.get::<State>().current());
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
delegate_layer_shell!(Host);

#[cfg(test)]
mod tests {
    use super::*;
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
