//! Presentation-only translation. Time is supplied by the caller.
use super::Slot;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, Default, Eq, PartialEq)]
pub enum Easing {
    Linear,
    #[default]
    EaseOutCubic,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct Animation {
    pub enabled: bool,
    pub duration: Duration,
    pub easing: Easing,
}

impl Default for Animation {
    fn default() -> Self {
        Self {
            enabled: false,
            duration: Duration::from_millis(180),
            easing: Easing::default(),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Motion {
    start: Instant,
    settings: Animation,
    from: Slot,
}

impl Motion {
    /// Skip resizes, output transitions and invisible travel. The existing
    /// frame is the new starting point when input interrupts a transition.
    /// A window counts as visible within a reach of its area, for its shadow.
    pub fn start(
        from: Slot,
        to: Slot,
        settings: Animation,
        now: Instant,
        reach: i32,
    ) -> Option<Self> {
        if !settings.enabled
            || settings.duration.is_zero()
            || from == to
            || from.id != to.id
            || from.area != to.area
            || from.floating != to.floating
            || from.width != to.width
            || from.height != to.height
            || from.border != to.border
        {
            return None;
        }
        let size = (to.width, to.height);
        let hidden = |mut slot: Slot| {
            slot.area.x -= reach;
            slot.area.y -= reach;
            slot.area.width += 2 * reach;
            slot.area.height += 2 * reach;
            slot.frame(size).is_none()
        };
        if hidden(from) && hidden(to) {
            return None;
        }
        Some(Self {
            start: now,
            settings,
            from,
        })
    }

    /// Return a sample and whether another frame is necessary.
    pub fn sample(self, to: Slot, now: Instant) -> (Slot, bool) {
        let elapsed = now.saturating_duration_since(self.start);
        if elapsed >= self.settings.duration {
            return (to, false);
        }
        let t = elapsed.as_secs_f64() / self.settings.duration.as_secs_f64();
        let progress = match self.settings.easing {
            Easing::Linear => t,
            Easing::EaseOutCubic => 1.0 - (1.0 - t).powi(3),
        };
        let interpolate =
            |a: i64, b: i64| (a as f64 + (b as f64 - a as f64) * progress).round() as i64;
        let slot = Slot {
            x: interpolate(self.from.x, to.x),
            y: interpolate(self.from.y, to.y),
            ..to
        };
        (slot, true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{Rect, WindowId};

    fn slot(x: i32) -> Slot {
        let area = Rect {
            x: 0,
            y: 0,
            width: 1000,
            height: 500,
        };
        Slot::floating(
            WindowId(1),
            area,
            Rect {
                x,
                y: 0,
                width: 200,
                height: 300,
            },
            0,
        )
    }

    #[test]
    fn interruption_starts_from_sample_and_lands_exactly() {
        let start = Instant::now();
        let duration = Duration::from_millis(100);
        let options = Animation {
            enabled: true,
            duration,
            easing: Easing::EaseOutCubic,
        };
        let motion = Motion::start(slot(0), slot(800), options, start, 0).unwrap();
        assert_eq!(motion.sample(slot(800), start), (slot(0), true));
        let half = start + duration / 2;
        let (current, _) = motion.sample(slot(800), half);
        assert_eq!(current, slot(700));
        let reverse = Motion::start(
            current,
            slot(0),
            Animation {
                easing: Easing::Linear,
                ..options
            },
            half,
            0,
        )
        .unwrap();
        assert_eq!(reverse.sample(slot(0), half), (current, true));
        assert_eq!(reverse.sample(slot(0), start + duration), (slot(350), true));
        assert_eq!(reverse.sample(slot(0), half + duration), (slot(0), false));
    }

    #[test]
    fn no_frames_for_disabled_stationary_or_resized_slots() {
        let now = Instant::now();
        assert!(Motion::start(slot(0), slot(1), Animation::default(), now, 0).is_none());
        let options = Animation {
            enabled: true,
            ..Animation::default()
        };
        assert!(Motion::start(slot(1), slot(1), options, now, 0).is_none());
        assert!(
            Motion::start(
                slot(0),
                Slot {
                    width: 33,
                    ..slot(1)
                },
                options,
                now,
                0,
            )
            .is_none()
        );
        assert!(
            Motion::start(
                slot(0),
                slot(1),
                Animation {
                    duration: Duration::ZERO,
                    ..options
                },
                now,
                0,
            )
            .is_none()
        );
    }

    #[test]
    fn a_window_moves_while_its_shadow_is_visible() {
        let options = Animation {
            enabled: true,
            ..Animation::default()
        };
        // Both places are left of the area, one of them by 10.
        let start = |reach| Motion::start(slot(-210), slot(-900), options, Instant::now(), reach);
        assert!(start(0).is_none() && start(10).is_none());
        assert!(start(11).is_some());
    }
}
