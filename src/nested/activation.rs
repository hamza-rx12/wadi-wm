//! xdg-activation: an app asks to bring a window forward, for example a
//! browser that opened a link. That takes a token from recent input, so
//! nothing can steal the focus by itself. The window manager handles it like
//! a click on that window.
use super::{Host, wm::Input};
use smithay::{
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    wayland::xdg_activation::{
        XdgActivationHandler, XdgActivationState, XdgActivationToken, XdgActivationTokenData,
    },
};
use std::time::Duration;

/// Long enough for a program that starts slowly.
const VALID: Duration = Duration::from_secs(10);

impl Host {
    /// A token for a program that the user just started. One that already runs
    /// can then show its window instead of opening another.
    pub(super) fn launch_token(&mut self) -> String {
        self.forget_old_tokens();
        let (token, _) = self.activation.create_external_token(None);
        token.to_string()
    }

    fn forget_old_tokens(&mut self) {
        self.activation
            .retain_tokens(|_, data| data.timestamp.elapsed() < VALID);
    }
}

impl XdgActivationHandler for Host {
    fn activation_state(&mut self) -> &mut XdgActivationState {
        &mut self.activation
    }

    fn token_created(&mut self, _: XdgActivationToken, data: XdgActivationTokenData) -> bool {
        self.forget_old_tokens();
        let (Some(client), Some((serial, seat))) = (&data.client_id, &data.serial) else {
            return false;
        };
        self.screen.is_none()
            && self.seat.owns(seat)
            && self.clipboard.recent(client, (*serial).into())
    }

    fn request_activation(
        &mut self,
        token: XdgActivationToken,
        data: XdgActivationTokenData,
        surface: WlSurface,
    ) {
        self.activation.remove_token(&token);
        if data.timestamp.elapsed() >= VALID
            || self.screen.is_some()
            || self.popups.grabbed().is_some()
            || !self.managed()
        {
            return;
        }
        // A new window is not here yet. The window manager places it anyway.
        if let Some(id) = self.id(&surface)
            && (self.engine.busy() || self.engine.decisions().focus() != Some(id))
        {
            self.dispatch(Input::Focus(id));
        }
    }
}
smithay::delegate_xdg_activation!(Host);
