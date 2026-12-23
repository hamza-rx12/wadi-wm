//! Compile only for the disposable test session. Each input record is a single
//! atomic write to the private stdin pipe. No input goes to the outer display.
use super::{Host, Result};
use smithay::{
    backend::input::KeyState,
    reexports::calloop::{Interest, LoopHandle, Mode, PostAction, generic::Generic},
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
    pub timing: Timing,
    pub dispatches: u64,
    pub submissions: u64,
    pub wakes: u64,
    pub deadlines: u64,
    pub redraws: u64,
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
            match op {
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
                7 if x <= 4 => host.topology(host.outputs.size, x),
                _ => return Err(io::Error::other("invalid input record")),
            }
            Ok(PostAction::Continue)
        },
    )?;
    Ok(())
}
