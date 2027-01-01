//! Compile only for the disposable test session. Each input record is a single
//! atomic write to the private stdin pipe. No input goes to the outer display.
use super::{Host, Management, Result, manager::View};
use smithay::{
    backend::input::KeyState,
    reexports::calloop::{Interest, LoopHandle, Mode, PostAction, generic::Generic},
    wayland::{compositor::with_states, shell::xdg::XdgToplevelSurfaceData},
};
use std::{io, time::Duration};

#[derive(Default)]
pub(super) struct Timing {
    pub enabled: bool,
    pub dispatch: Duration,
    pub clients: Duration,
    pub policy: Duration,
    pub render: Duration,
    pub damage: Duration,
    pub draw: Duration,
    pub submit: Duration,
}

pub(super) fn calls() -> [u64; 3] {
    let (updates, proposals) = wadi::wm::policy_calls();
    [updates, proposals, crate::config::policy::LUA_CALLS.get()]
}

#[derive(Default)]
pub(super) struct Counts {
    pub boxes: bool,
    pub trace: Option<std::time::Instant>,
    pub timing: Timing,
    pub dispatches: u64,
    pub submissions: u64,
    pub wakes: u64,
    pub deadlines: u64,
    pub redraws: u64,
}

pub(super) fn lock_observer() -> bool {
    std::env::var("WADI_NESTED_LOCK_PROBE").as_deref() == Ok("1")
        && std::env::var("WADI_NESTED_FIXTURE").as_deref() == Ok("1")
        && std::env::var("WLR_BACKENDS").as_deref() == Ok("headless")
}

pub(super) fn register(sources: &LoopHandle<'_, Host>) -> Result<()> {
    if std::env::var("WADI_NESTED_FIXTURE").as_deref() != Ok("1") {
        return Ok(());
    }
    if std::env::var("WLR_BACKENDS").as_deref() != Ok("headless") {
        return Err("fixture requires headless session".into());
    }
    sources.insert_source(
        Generic::new(io::stdin(), Interest::READ, Mode::Level),
        |_, _, host| {
            let mut packet = [0; 5];
            match rustix::io::read(io::stdin(), &mut packet[..])? {
                5 => {}
                0 => return Ok(PostAction::Remove),
                _ => return Err(io::Error::other("partial test input")),
            }
            let [op, a, b, c, d] = packet;
            let x = u16::from_le_bytes([a, b]);
            let y = u16::from_le_bytes([c, d]);
            if op <= 3 {
                trace_frame!(host, "input {op} {x} {y}");
            }
            host.idle.touched |= matches!(op, 0 | 2 | 3 | 16 | 19 | 20);
            match op {
                13 => println!("blank {}", host.screen.as_ref().map_or(0, |s| s.ticket())),
                14 | 15 => {
                    let ticket = u32::from_le_bytes([a, b, c, d]);
                    if let Some(screen) = &mut host.screen
                        && screen.observe(ticket, op == 14)
                    {
                        host.dirty = true;
                        host.lock_focus();
                    }
                }
                12 => println!(
                    "resources {} {} {} {} {} {} {} {} {}",
                    host.mapped.len(),
                    host.engine.live().windows().len(),
                    host.shell.toplevel_surfaces().len(),
                    host.popups.items.len(),
                    host.panels.items.len(),
                    host.outputs.heads.len(),
                    host.presented.capacity(),
                    host.scratch.capacity(),
                    host.blur.made.get()
                ),
                11 => host.counts.boxes = x != 0,
                10 => {
                    host.frames.full = true;
                    host.dirty = true;
                }
                9 => {
                    host.counts.trace = (x != 0).then(std::time::Instant::now);
                }
                0 => host.key(
                    (u32::from(x) + 8).into(),
                    if y == 0 {
                        KeyState::Released
                    } else {
                        KeyState::Pressed
                    },
                    0,
                ),
                1 => host.activate(x != 0),
                2 => host.motion((f64::from(x), f64::from(y)).into(), 0),
                3 => host.button(
                    u32::from(x),
                    if y == 0 {
                        smithay::backend::input::ButtonState::Released
                    } else {
                        smithay::backend::input::ButtonState::Pressed
                    },
                    0,
                ),
                4 => println!(
                    "counts {} {}",
                    host.counts.dispatches, host.counts.submissions
                ),
                5 => {
                    let (seq, queue, busy) = host.engine.status();
                    println!(
                        "wm {seq} {queue} {} {} {}",
                        u8::from(busy),
                        host.mapped.len(),
                        u8::from(host.managed())
                    );
                }
                6 => {
                    let c = &host.counts;
                    let [updates, proposals, lua] = host.engine.calls;
                    println!(
                        "metrics {} {} {} {} {} {updates} {proposals} {lua}",
                        c.wakes, c.deadlines, c.redraws, c.submissions, c.dispatches
                    );
                }
                8 => {
                    let t = &mut host.counts.timing;
                    t.enabled = true;
                    println!(
                        "timing {} {} {} {} {} {} {}",
                        t.dispatch.as_nanos(),
                        t.clients.as_nanos(),
                        t.policy.as_nanos(),
                        t.render.as_nanos(),
                        t.damage.as_nanos(),
                        t.draw.as_nanos(),
                        t.submit.as_nanos()
                    );
                }
                16 => {
                    let delta = (f64::from(x.cast_signed()), f64::from(y.cast_signed())).into();
                    host.relative_motion(&smithay::input::pointer::RelativeMotionEvent {
                        delta,
                        delta_unaccel: delta.upscale(2.),
                        utime: 0,
                    });
                }
                19 if y == 0 => host.swipe_begin(x.into(), 0),
                19 => host.swipe_end(y == 2, 0),
                20 => host.swipe_update(
                    (f64::from(x.cast_signed()), f64::from(y.cast_signed())).into(),
                    0,
                ),
                21 => {
                    let name = match &host.cursor.image {
                        smithay::input::pointer::CursorImageStatus::Named(icon) => icon.name(),
                        _ => "client",
                    };
                    println!("shape {name}");
                }
                // Draw every shape here, as a host without an outer cursor.
                17 => {
                    host.cursor.own = x != 0;
                    host.cursor.changed = true;
                    host.restore_pointer();
                }
                18 => {
                    let at = host.pointer.at().unwrap_or_default();
                    print!("cursor {} {}", at.x, at.y);
                    for shot in &host.cursor.presented {
                        let r = shot.rect;
                        print!(" {} {} {} {}", r.loc.x, r.loc.y, r.size.w, r.size.h);
                    }
                    println!();
                }
                22 => println!("waiting {}", host.waiting()),
                7 if x <= 4 => host.topology(host.outputs.size, x),
                _ => return Err(io::Error::other("invalid input record")),
            }
            Ok(PostAction::Continue)
        },
    )?;
    Ok(())
}

impl Host {
    /// What the picture still waits for: an answer of the window manager, a look
    /// at the saved files, a frame that Wadi has to draw, and every window in
    /// sight that has not drawn the size it got last. A window out of sight may
    /// never draw it.
    fn waiting(&self) -> usize {
        let late = |view: &&View| {
            with_states(view.top.wl_surface(), |states| {
                let role = states.data_map.get::<XdgToplevelSurfaceData>();
                role.and_then(|role| role.lock().ok()).is_some_and(|role| {
                    let told = role.last_acked.as_ref().map(|state| state.size);
                    !role.pending_configures().is_empty()
                        || told.is_some_and(|size| size != role.current.size)
                })
            })
        };
        let places = self.presented.iter().filter(|p| p.popup.is_none());
        let windows = places.filter_map(|p| self.mapped.get(&p.slot.id));
        let (_, queue, busy) = self.engine.status();
        let own = [
            busy || matches!(self.management, Management::Replacing(_)),
            self.watch_timeout().is_some(),
            self.dirty || self.cursor.changed,
        ];
        queue + own.map(usize::from).iter().sum::<usize>() + windows.filter(late).count()
    }
}

// Smithay reports the current context at initialization. Subscribe only
// during that call, avoiding unsafe GL access and any frame-time logging.
pub(super) fn renderer_probe() -> Option<tracing_core::dispatcher::DefaultGuard> {
    use tracing_core::{Dispatch, dispatcher};
    (std::env::var("WADI_RENDERER_PROBE").as_deref() == Ok("1"))
        .then(|| dispatcher::set_default(&Dispatch::new(RendererProbe)))
}

struct RendererProbe;

impl tracing_core::Subscriber for RendererProbe {
    fn enabled(&self, meta: &tracing_core::Metadata<'_>) -> bool {
        meta.is_event()
            && meta.target().starts_with("smithay::backend::")
            && *meta.level() == tracing_core::Level::INFO
    }
    fn event(&self, event: &tracing_core::Event<'_>) {
        event.record(
            &mut |field: &tracing_core::Field, value: &dyn std::fmt::Debug| {
                if field.name() == "message" {
                    let text = format!("{value:?}");
                    if text.starts_with("GL ") || text.starts_with("EGL Version:") {
                        diagnostic!("renderer-probe {text}");
                    }
                }
            },
        );
    }

    // No spans are enabled.
    fn new_span(&self, _: &tracing_core::span::Attributes<'_>) -> tracing_core::span::Id {
        tracing_core::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing_core::span::Id, _: &tracing_core::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing_core::span::Id, _: &tracing_core::span::Id) {}
    fn enter(&self, _: &tracing_core::span::Id) {}
    fn exit(&self, _: &tracing_core::span::Id) {}
}
