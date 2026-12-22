//! Compile only for the disposable test session. Each input record is a single
//! atomic write to the private stdin pipe. No input goes to the outer display.
use super::{Host, Result};
use smithay::{
    backend::input::KeyState,
    reexports::calloop::{Interest, LoopHandle, Mode, PostAction, generic::Generic},
};
use std::io;

pub(super) fn register(sources: &LoopHandle<'_, Host>) -> Result<()> {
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
                _ => return Err(io::Error::other("invalid input record")),
            }
            Ok(PostAction::Continue)
        },
    )?;
    Ok(())
}
