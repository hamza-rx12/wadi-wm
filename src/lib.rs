//! Wadi's display-independent window management policy.
//!
//! A [desktop::Desktop] owns workspace selection across logical outputs.
//! Use [layout::Workspace] directly to experiment with a single tiled strip.
//! This example opens three columns, accepts each size proposal and checks
//! which windows would appear on a 1000×720 display.
//!
//! ```
//! use wadi::layout::{Options, Workspace};
//! use wadi_engine::{Rect, WindowId};
//!
//! let area = Rect { x: 0, y: 0, width: 1000, height: 720 };
//! let mut strip = Workspace::default();
//! for id in 1..=3 {
//!     strip.insert(WindowId(id));
//! }
//! let mut visible = Vec::new();
//! strip.arrange(area, Options::default(), |slot| {
//!     if slot.frame((slot.width, slot.height)).is_some() {
//!         visible.push(slot.id);
//!     }
//! });
//! assert_eq!(visible, [WindowId(2), WindowId(3)]);
//! ```
#![forbid(unsafe_code)]
// The example and the configuration name this library like any other user.
extern crate self as wadi;

// A closed log pipe or a full disk must not bring down the desktop.
macro_rules! diagnostic {
    ($($arg:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stderr().lock(), $($arg)*);
    }};
}

pub mod config;
pub mod desktop;
#[path = "../examples/floating_rust/mod.rs"]
pub mod floating_rust;
pub mod input;
pub mod layout;
pub mod managers;
