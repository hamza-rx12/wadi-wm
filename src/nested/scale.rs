//! Tell clients which scale to draw at. Clients that ask for a fractional
//! scale submit exact pixels through a viewport. The others follow the whole
//! scale of wl_output.
use super::{
    Host,
    outputs::{Outputs, Scale},
};
use smithay::{
    delegate_fractional_scale, delegate_viewporter,
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    wayland::{
        compositor::{TraversalAction, get_parent, with_states, with_surface_tree_downward},
        fractional_scale::{FractionalScaleHandler, with_fractional_scale},
    },
};

/// Announce a scale to a surface and everything below it. Runs for every
/// drawn window, so an unchanged root ends it.
pub(super) fn announce(root: &WlSurface, scale: Scale) {
    let factor = scale.factor();
    let known = with_states(root, |states| {
        with_fractional_scale(states, |s| s.preferred_scale() == Some(factor))
    });
    if known {
        return;
    }
    with_surface_tree_downward(
        root,
        (),
        |_, _, _| TraversalAction::DoChildren(()),
        |_, states, _| with_fractional_scale(states, |s| s.set_preferred_scale(factor)),
        |_, _, _| true,
    );
}

fn top(surface: &WlSurface) -> WlSurface {
    let mut root = surface.clone();
    while let Some(parent) = get_parent(&root) {
        root = parent;
    }
    root
}

impl Host {
    /// The scale of the output that shows a surface, or most likely will.
    fn scale_of(&self, surface: &WlSurface) -> Option<Scale> {
        let root = top(surface);
        let panel = self
            .panels
            .items
            .iter()
            .find(|p| p.surface.wl_surface() == &root)
            .map(|p| p.head);
        let owner = || {
            self.id(&root).or_else(|| {
                let popups = self.popups.items.iter();
                popups
                    .filter(|p| p.surface.wl_surface() == &root)
                    .map(|p| p.owner)
                    .next()
            })
        };
        let window = || self.mapped.get(&owner()?)?.head;
        let cover = || self.screen.as_ref()?.head_of(&root);
        // The focused window's output usually receives the next one.
        let likely = || self.mapped.get(&self.engine.decisions().focus()?)?.head;
        panel
            .or_else(window)
            .or_else(cover)
            .or_else(likely)
            .and_then(|id| self.outputs.get(id))
            .or(self.outputs.heads.first())
            .map(|head| head.projection.scale)
    }

    /// Call when a surface gains a role, a parent or a scale object.
    pub(super) fn announce_scale(&self, surface: &WlSurface) {
        if let Some(scale) = self.scale_of(surface) {
            announce(surface, scale);
        }
    }

    /// Reach surfaces that are not drawn again on their own.
    pub(super) fn announce_scales(&self) {
        let windows = self.mapped.values().map(|v| v.top.wl_surface());
        let popups = self.popups.items.iter().map(|p| p.surface.wl_surface());
        let panels = self.panels.items.iter().map(|p| p.surface.wl_surface());
        let covers = self.screen.iter().flat_map(|s| s.roots());
        for surface in windows.chain(popups).chain(panels).chain(covers) {
            self.announce_scale(surface);
        }
    }
}

impl Outputs {
    pub fn name(&self, port: u8) -> String {
        if self.kms_refresh[port as usize].is_some() {
            // The kernel's connector name. Only virtual ones are accepted.
            format!("Virtual-{}", port + 1)
        } else {
            format!("nested-{port}")
        }
    }

    /// The configured scale of an output, or the given default.
    pub fn scale(&self, port: u8, default: Scale) -> Scale {
        self.scales
            .get(&self.name(port))
            .map_or(default, |&scale| Scale::new(scale))
    }
}

impl FractionalScaleHandler for Host {
    fn new_fractional_scale(&mut self, surface: WlSurface) {
        // The scale may be known already, but its object is new.
        if let Some(scale) = self.scale_of(&surface) {
            with_states(&surface, |states| {
                with_fractional_scale(states, |s| s.set_preferred_scale(scale.factor()));
            });
        }
    }
}
delegate_fractional_scale!(Host);
delegate_viewporter!(Host);
