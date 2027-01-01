//! Report when the compositor calls the user idle, and hold that back.
use super::Client;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use wayland_client::{
    Connection, Dispatch, QueueHandle, delegate_noop,
    globals::GlobalList,
    protocol::{wl_seat::WlSeat, wl_surface::WlSurface},
};
use wayland_protocols::{
    ext::idle_notify::v1::client::{
        ext_idle_notification_v1::{Event, ExtIdleNotificationV1},
        ext_idle_notifier_v1::ExtIdleNotifierV1,
    },
    wp::idle_inhibit::zv1::client::{
        zwp_idle_inhibit_manager_v1::ZwpIdleInhibitManagerV1,
        zwp_idle_inhibitor_v1::ZwpIdleInhibitorV1,
    },
};

delegate_noop!(Client: ignore ExtIdleNotifierV1);
delegate_noop!(Client: ZwpIdleInhibitManagerV1);
delegate_noop!(Client: ZwpIdleInhibitorV1);

pub(super) struct Idle {
    manager: ZwpIdleInhibitManagerV1,
    inhibitor: Option<ZwpIdleInhibitorV1>,
}

impl Idle {
    /// The second timer sees only input and ignores every inhibitor.
    pub fn new(
        globals: &GlobalList,
        seat: &WlSeat,
        timeout: Duration,
        qh: &QueueHandle<Client>,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let notifier: ExtIdleNotifierV1 = globals.bind(qh, 2..=2, ())?;
        let timeout = timeout.as_millis() as u32;
        notifier.get_idle_notification(timeout, seat, qh, "user");
        notifier.get_input_idle_notification(timeout, seat, qh, "input");
        Ok(Self {
            manager: globals.bind(qh, 1..=1, ())?,
            inhibitor: None,
        })
    }

    pub fn inhibit(&mut self, surface: &WlSurface, qh: &QueueHandle<Client>) {
        self.inhibitor = Some(self.manager.create_inhibitor(surface, qh, ()));
    }

    pub fn release(&mut self) {
        if let Some(inhibitor) = self.inhibitor.take() {
            inhibitor.destroy();
        }
    }
}

impl Dispatch<ExtIdleNotificationV1, &'static str> for Client {
    fn event(
        _: &mut Self,
        _: &ExtIdleNotificationV1,
        event: Event,
        name: &&'static str,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let what = match event {
            Event::Idled => "idled",
            Event::Resumed => "resumed",
            _ => return,
        };
        // A clock that the test can read as well.
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        println!("{name} {what} {}", now.unwrap_or_default().as_millis());
    }
}
