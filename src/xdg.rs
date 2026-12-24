//! Shared xdg-shell lifecycle for the two Smithay hosts.
use smithay::{
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    wayland::shell::xdg::{SurfaceCachedState, XdgToplevelSurfaceData},
};

pub fn reset_unmapped(root: &WlSurface) {
    // Unmap discards the role state, including outstanding configures.
    smithay::wayland::compositor::with_states(root, |states| {
        if let Some(role) = states.data_map.get::<XdgToplevelSurfaceData>()
            && let Ok(mut role) = role.lock()
        {
            *role = Default::default();
        }
        let mut cache = states.cached_state.get::<SurfaceCachedState>();
        *cache.current() = Default::default();
        *cache.pending() = Default::default();
    });
}
