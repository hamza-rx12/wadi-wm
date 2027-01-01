//! Wadi's display-independent window management policy.
//!
//! A [desktop::Desktop] owns workspace selection across logical outputs.
//! Use [layout::Workspace] directly to experiment with a single tiled strip.
//! This example opens three columns, accepts each size proposal and checks
//! which windows would appear on a 1000×720 display.
//!
//! ```
//! use wadi::layout::{Options, Rect, WindowId, Workspace};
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
pub mod desktop;
pub mod layout;
pub use wadi_engine as wm;
