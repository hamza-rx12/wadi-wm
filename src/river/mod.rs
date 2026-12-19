mod protocol;

use std::error::Error;
use wayland_client::{
    Connection, Dispatch, QueueHandle,
    globals::{GlobalListContents, registry_queue_init},
    protocol::wl_registry,
};

struct State;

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

pub fn probe() -> Result<(), Box<dyn Error>> {
    let conn = Connection::connect_to_env().map_err(|e| {
        format!("connecting to Wayland (check WAYLAND_DISPLAY and XDG_RUNTIME_DIR): {e}")
    })?;
    let (globals, _) = registry_queue_init::<State>(&conn)?;
    let version = globals.contents().with_list(|list| {
        let mut version = None;
        for global in list {
            if global.interface.starts_with("river_") {
                println!("{} v{}", global.interface, global.version);
            }
            if global.interface == "river_window_manager_v1" {
                version = Some(global.version);
            }
        }
        version
    });
    check_version(version)?;
    Ok(())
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
