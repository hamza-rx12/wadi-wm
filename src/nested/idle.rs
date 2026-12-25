//! Tell programs when the user is away. What Wadi does itself is in away.rs.
use super::Host;
use smithay::{
    input::Seat,
    reexports::{
        calloop::LoopHandle,
        wayland_server::{DisplayHandle, Resource, protocol::wl_surface::WlSurface},
    },
    wayland::{
        compositor::get_parent,
        idle_inhibit::{IdleInhibitHandler, IdleInhibitManagerState},
        idle_notify::{IdleNotifierHandler, IdleNotifierState},
    },
};

pub(super) struct Idle {
    notifier: IdleNotifierState<Host>,
    /// One entry per inhibitor, visible or not.
    inhibitors: Vec<WlSurface>,
    /// Input arrived in this turn of the loop. A fast mouse then restarts the
    /// timers once per turn and not once per event.
    pub touched: bool,
}

impl Idle {
    pub fn new(display: &DisplayHandle, sources: LoopHandle<'static, Host>) -> Self {
        IdleInhibitManagerState::new::<Host>(display);
        Self {
            notifier: IdleNotifierState::new(display, sources),
            inhibitors: Vec::new(),
            touched: false,
        }
    }
}

impl Host {
    /// Call after drawing, because only what is on screen can hold idling back.
    pub(super) fn update_idle(&mut self) {
        let touched = std::mem::take(&mut self.idle.touched);
        if touched {
            let seat: Seat<Self> = self.seat.clone();
            self.idle.notifier.notify_activity(&seat);
        }
        // A program on the bus has no surface to look at. Like one that is
        // hidden, it does not count behind a lock or another console.
        let asked = self.helper.stay_awake() && self.active && self.screen.is_none();
        let inhibited = asked || self.inhibitor_shown();
        self.idle.notifier.set_is_inhibited(inhibited);
        if touched || inhibited || self.away.held() {
            self.away.restart(inhibited);
        }
    }

    fn inhibitor_shown(&mut self) -> bool {
        self.idle.inhibitors.retain(Resource::is_alive);
        // Nothing here is visible from another console.
        if self.idle.inhibitors.is_empty() || !self.active {
            return false;
        }
        let mut roots = self.idle.inhibitors.clone();
        for surface in &mut roots {
            while let Some(parent) = get_parent(surface) {
                *surface = parent;
            }
        }
        // Under a lock this visits only the surfaces of the lock program.
        let mut shown = false;
        let power = std::mem::take(&mut self.power);
        self.presented_roots(|root, output| {
            shown |= roots.contains(root) && !power.dark(output);
        });
        self.power = power;
        shown
    }
}

impl IdleNotifierHandler for Host {
    fn idle_notifier_state(&mut self) -> &mut IdleNotifierState<Self> {
        &mut self.idle.notifier
    }
}
impl IdleInhibitHandler for Host {
    fn inhibit(&mut self, surface: WlSurface) {
        self.idle.inhibitors.push(surface);
    }
    fn uninhibit(&mut self, surface: WlSurface) {
        let list = &mut self.idle.inhibitors;
        if let Some(i) = list.iter().position(|s| *s == surface) {
            list.swap_remove(i);
        }
    }
}
smithay::delegate_idle_notify!(Host);
smithay::delegate_idle_inhibit!(Host);
