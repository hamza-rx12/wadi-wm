//! The extensions refer to types in the window management protocol.
use ::wayland_client;
use wayland_client::protocol::*;

pub mod __interfaces {
    use wayland_client::protocol::__interfaces::*;
    wayland_scanner::generate_interfaces!("protocols/river-window-management-v1.xml");
    mod xkb {
        use super::*;
        wayland_scanner::generate_interfaces!("protocols/river-xkb-bindings-v1.xml");
    }
    pub use xkb::*;
    mod layer {
        use super::*;
        wayland_scanner::generate_interfaces!("protocols/river-layer-shell-v1.xml");
    }
    pub use layer::*;
}
use self::__interfaces::*;

wayland_scanner::generate_client_code!("protocols/river-window-management-v1.xml");
wayland_scanner::generate_client_code!("protocols/river-xkb-bindings-v1.xml");
wayland_scanner::generate_client_code!("protocols/river-layer-shell-v1.xml");
