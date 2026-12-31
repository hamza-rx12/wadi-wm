//! Who draws a title bar. Wadi never does. "Server side" only tells an app to
//! leave its own out, and the border is the only decoration that Wadi adds.
use super::Host;
use smithay::{
    delegate_kde_decoration, delegate_xdg_decoration,
    reexports::{
        wayland_protocols::xdg::decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode,
        wayland_protocols_misc::server_decoration::server::{
            org_kde_kwin_server_decoration::{Mode as KdeMode, OrgKdeKwinServerDecoration},
            org_kde_kwin_server_decoration_manager::Mode as KdeDefault,
        },
        wayland_server::{DisplayHandle, WEnum, protocol::wl_surface::WlSurface},
    },
    wayland::{
        compositor::with_states,
        shell::{
            kde::decoration::{KdeDecorationHandler, KdeDecorationState},
            xdg::{
                ToplevelSurface,
                decoration::{XdgDecorationHandler, XdgDecorationState},
            },
        },
    },
};
use std::cell::Cell;

pub(super) struct Decorations {
    /// Apps draw their own title bars.
    title_bars: bool,
    /// Without and with title bars. Smithay tells each app that asks the
    /// default of the one in use. The first is also what apps can see, for
    /// good: xwayland-satellite 0.8.3 crashes when a global that it does not
    /// know goes away, and takes every X11 app with it.
    kde: [KdeDecorationState; 2],
}

impl Decorations {
    pub fn new(display: &DisplayHandle, title_bars: bool) -> Self {
        XdgDecorationState::new::<Host>(display);
        Self {
            title_bars,
            kde: [
                KdeDecorationState::new::<Host>(display, KdeDefault::Server),
                KdeDecorationState::new_with_filter::<Host, _>(display, KdeDefault::Client, |_| {
                    false
                }),
            ],
        }
    }
}

/// What a window with a decoration object asked for, if anything.
#[derive(Default)]
struct Wish(Cell<Option<Mode>>);

/// The setting wins over an app that would leave its title bar out. An app
/// that wants its own keeps it. Browsers, for example, put their tabs there.
fn answer(title_bars: bool, wish: Option<Mode>) -> Mode {
    if title_bars {
        Mode::ClientSide
    } else {
        wish.unwrap_or(Mode::ServerSide)
    }
}

impl Host {
    /// Put the answer into the next configure of a window that asked.
    pub(super) fn decorate(&self, top: &ToplevelSurface) {
        let wish = with_states(top.wl_surface(), |states| {
            states.data_map.get::<Wish>().map(|wish| wish.0.get())
        });
        if let Some(wish) = wish {
            let mode = answer(self.decorations.title_bars, wish);
            top.with_pending_state(|state| state.decoration_mode = Some(mode));
        }
    }

    fn wish(&self, top: &ToplevelSurface, mode: Option<Mode>) {
        with_states(top.wl_surface(), |states| {
            states.data_map.insert_if_missing(Wish::default);
            if let Some(wish) = states.data_map.get::<Wish>() {
                wish.0.set(mode);
            }
        });
        self.decorate(top);
        // The protocol wants an answer even if nothing changes. The first
        // configure is one too.
        if top.is_initial_configure_sent() {
            top.send_configure();
        }
    }

    pub(super) fn apply_title_bars(&mut self) {
        let Some(new) = self.engine.title_bars.take() else {
            return;
        };
        // A new configuration also gives blur another chance.
        self.blur.failed.set(false);
        if new == self.decorations.title_bars {
            return;
        }
        self.decorations.title_bars = new;
        for top in self.shell.toplevel_surfaces() {
            self.decorate(top);
            if top.is_initial_configure_sent() {
                top.send_pending_configure();
            }
        }
    }
}

impl XdgDecorationHandler for Host {
    fn new_decoration(&mut self, top: ToplevelSurface) {
        let again = with_states(top.wl_surface(), |states| {
            states.data_map.get::<Wish>().is_some()
        });
        if again && top.is_initial_configure_sent() {
            // Smithay remembers the answer to the previous object and would
            // stay silent, while the app waits for one. Change it back first.
            top.with_pending_state(|state| state.decoration_mode = None);
            top.send_configure();
        }
        self.wish(&top, None);
    }
    fn request_mode(&mut self, top: ToplevelSurface, mode: Mode) {
        self.wish(&top, Some(mode));
    }
    fn unset_mode(&mut self, top: ToplevelSurface) {
        self.wish(&top, None);
    }
}

impl KdeDecorationHandler for Host {
    fn kde_decoration_state(&self) -> &KdeDecorationState {
        &self.decorations.kde[usize::from(self.decorations.title_bars)]
    }
    fn request_mode(
        &mut self,
        _: &WlSurface,
        decoration: &OrgKdeKwinServerDecoration,
        mode: WEnum<KdeMode>,
    ) {
        if let WEnum::Value(mode) = mode {
            decoration.mode(if self.decorations.title_bars {
                KdeMode::Client
            } else {
                mode
            });
        }
    }
}
delegate_xdg_decoration!(Host);
delegate_kde_decoration!(Host);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_app_keeps_its_own_title_bar_only_if_it_asks_or_the_user_does() {
        use Mode::{ClientSide, ServerSide};
        assert_eq!(answer(false, None), ServerSide);
        assert_eq!(answer(false, Some(ServerSide)), ServerSide);
        assert_eq!(answer(false, Some(ClientSide)), ClientSide);
        assert_eq!(answer(true, Some(ServerSide)), ClientSide);
        assert_eq!(answer(true, None), ClientSide);
    }
}
