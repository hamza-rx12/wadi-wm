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
            // What the host supports outlives the mapping. An empty set would
            // tell the client to hide its buttons.
            let capabilities = role.current.capabilities.clone();
            *role = Default::default();
            role.current.capabilities = capabilities;
        }
        let mut cache = states.cached_state.get::<SurfaceCachedState>();
        *cache.current() = Default::default();
        *cache.pending() = Default::default();
    });
}
