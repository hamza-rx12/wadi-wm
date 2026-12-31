//! xdg-activation: an app asks to bring a window forward, for example a
//! browser that opened a link. That takes a token from recent input, so
//! nothing can steal the focus by itself. The window manager decides what
//! forward means. Other requests of apps and bars wait here for it as well.
use super::{Host, Management, wm::Input};
use smithay::{
    reexports::wayland_server::{DisplayHandle, Resource, protocol::wl_surface::WlSurface},
    wayland::xdg_activation::{
        XdgActivationHandler, XdgActivationState, XdgActivationToken, XdgActivationTokenData,
    },
};
use std::time::Duration;
use wadi::{desktop::OutputId, layout::WindowId};

/// Long enough for a program that starts slowly.
const VALID: Duration = Duration::from_secs(10);
/// More than anyone needs within that time.
const TOKENS: usize = 64;

pub(super) struct Activation {
    state: XdgActivationState,
    /// The last request counts. The window manager hears of it when it is free,
    /// so an app cannot flood it. A window list can want fullscreen as well.
    next: Option<(WindowId, bool)>,
    /// Workspaces that a bar wants to see, before that window. Each is here
    /// once, so there are never more than exist.
    workspaces: Vec<(OutputId, u32)>,
    /// One wish of a kind for each window, so an app cannot flood it either.
    wishes: Vec<(WindowId, Wish)>,
    /// Windows whose apps wait for an answer.
    owed: Vec<WindowId>,
}

#[derive(Clone, Copy, PartialEq)]
enum Wish {
    Maximize(bool),
    Minimize,
    /// Only if it is minimized once the window manager has answered.
    Return,
}

/// Marks a token that came from input. Without it, an app can only choose
/// among its own windows while it has the focus.
struct Asked;

impl Activation {
    pub fn new(display: &DisplayHandle) -> Self {
        Self {
            state: XdgActivationState::new::<Host>(display),
            next: None,
            workspaces: Vec::new(),
            wishes: Vec::new(),
            owed: Vec::new(),
        }
    }

    /// Go to a workspace, once the window manager is free.
    pub fn show(&mut self, output: OutputId, number: u32) {
        self.next = None;
        self.workspaces.retain(|w| *w != (output, number));
        self.workspaces.push((output, number));
    }

    /// Bring a window forward, once the window manager is free.
    pub fn ask(&mut self, id: WindowId, fullscreen: bool) {
        self.not_minimized(id);
        let same = self.next.filter(|(next, _)| *next == id);
        self.next = Some((id, fullscreen || same.is_some_and(|(_, full)| full)));
    }

    /// Whoever wants this window out of fullscreen came last.
    pub fn not_fullscreen(&mut self, id: WindowId) {
        if let Some((next, fullscreen)) = &mut self.next
            && *next == id
        {
            *fullscreen = false;
        }
    }

    pub fn maximize(&mut self, id: WindowId, on: bool) {
        self.wishes.retain(|w| *w != (id, Wish::Maximize(!on)));
        self.wish(id, Wish::Maximize(on));
    }

    /// Whatever came last counts, so this replaces a wish to see the window.
    pub fn minimize(&mut self, id: WindowId) {
        self.next = self.next.filter(|(next, _)| *next != id);
        self.wishes.retain(|w| *w != (id, Wish::Return));
        self.wish(id, Wish::Minimize);
    }

    pub fn unminimize(&mut self, id: WindowId) {
        self.not_minimized(id);
        self.wish(id, Wish::Return);
    }

    fn not_minimized(&mut self, id: WindowId) {
        self.wishes.retain(|w| *w != (id, Wish::Minimize));
    }

    fn wish(&mut self, id: WindowId, wish: Wish) {
        if !self.wishes.contains(&(id, wish)) {
            self.wishes.push((id, wish));
        }
    }

    pub fn owe(&mut self, id: WindowId) {
        if !self.owed.contains(&id) {
            self.owed.push(id);
        }
    }

    /// Any configure event answers.
    pub fn answered(&mut self, id: WindowId) {
        self.owed.retain(|w| *w != id);
    }

    /// Windows without an answer, and without a wish that still waits.
    pub fn unanswered(&mut self) -> Vec<WindowId> {
        let wishes = &self.wishes;
        let ready = |id: &mut WindowId| !wishes.iter().any(|(w, _)| w == id);
        self.owed.extract_if(.., ready).collect()
    }

    fn forget_old_tokens(&mut self) {
        self.state
            .retain_tokens(|_, data| data.timestamp.elapsed() < VALID);
    }
}

impl Host {
    /// A token for a program that the user just started. One that already runs
    /// can then show its window instead of opening another.
    pub(super) fn launch_token(&mut self) -> String {
        self.activation.forget_old_tokens();
        let data = XdgActivationTokenData::default();
        data.user_data.insert_if_missing(|| Asked);
        let (token, _) = self.activation.state.create_external_token(data);
        token.to_string()
    }

    /// Not only for the user. An app can also open or change while locked.
    fn apply_wishes(&mut self) {
        while !self.activation.wishes.is_empty() && !self.engine.busy() {
            if !self.managed() {
                // A new window manager can still answer, but not a missing one.
                if self.management == Management::Stopped {
                    self.activation.wishes.clear();
                }
                break;
            }
            let (id, wish) = self.activation.wishes.remove(0);
            let Some(view) = self.mapped.get(&id) else {
                continue;
            };
            match wish {
                Wish::Maximize(on) if self.abilities.maximize => {
                    self.dispatch(Input::Maximize(id, on));
                }
                Wish::Minimize if self.abilities.minimize => self.dispatch(Input::Minimize(id)),
                Wish::Return if view.minimized && self.screen.is_none() => {
                    self.leave_panel();
                    self.dispatch(Input::Reveal(id));
                }
                _ => {}
            }
        }
    }

    pub(super) fn apply_activation(&mut self) {
        self.apply_wishes();
        while !self.activation.workspaces.is_empty() && !self.engine.busy() {
            if !self.managed() || self.screen.is_some() {
                self.activation.workspaces.clear();
                break;
            }
            let (output, number) = self.activation.workspaces.remove(0);
            self.leave_panel();
            self.dispatch(Input::Workspace(output, number));
        }
        if self.activation.next.is_none() || (self.managed() && self.engine.busy()) {
            return;
        }
        let Some((id, fullscreen)) = self.activation.next.take() else {
            return;
        };
        if !self.managed() || self.screen.is_some() {
            return;
        }
        let Some(top) = self.mapped.get(&id).map(|view| view.top.clone()) else {
            return;
        };
        self.leave_panel();
        if self.engine.decisions().focus() != Some(id) {
            self.dispatch(Input::Reveal(id));
        }
        // It lasts only for the window with the focus.
        if fullscreen && self.mapped.get(&id).is_some_and(|v| !v.fullscreen) {
            self.request_fullscreen(&top, true);
        }
    }

    /// Like a click on a window, a request ends work in a panel.
    fn leave_panel(&mut self) {
        if self.panels.selected.take().is_some() {
            self.sync_focus();
        }
    }
}

impl XdgActivationHandler for Host {
    fn activation_state(&mut self) -> &mut XdgActivationState {
        &mut self.activation.state
    }

    fn token_created(&mut self, _: XdgActivationToken, data: XdgActivationTokenData) -> bool {
        self.activation.forget_old_tokens();
        let Some(client) = &data.client_id else {
            return false;
        };
        if self.screen.is_some() || self.activation.state.tokens().count() >= TOKENS {
            return false;
        }
        if let Some((serial, seat)) = &data.serial
            && self.seat.owns(seat)
            && self.clipboard.input(client, (*serial).into(), VALID)
        {
            data.user_data.insert_if_missing(|| Asked);
            return true;
        }
        self.clipboard.focused(client)
    }

    fn request_activation(
        &mut self,
        token: XdgActivationToken,
        data: XdgActivationTokenData,
        surface: WlSurface,
    ) {
        self.activation.state.remove_token(&token);
        let own = || {
            let client = surface.client();
            client.is_some_and(|c| self.clipboard.focused(&c.id()))
        };
        if data.timestamp.elapsed() >= VALID
            || self.screen.is_some()
            || self.popups.grabbed().is_some()
            || !(data.user_data.get::<Asked>().is_some() || own())
        {
            return;
        }
        // A new window is not here yet. The window manager places it anyway.
        if let Some(id) = self.id(&surface) {
            self.activation.ask(id, false);
        }
    }
}
smithay::delegate_xdg_activation!(Host);
