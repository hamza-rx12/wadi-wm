//! One outstanding redraw per output. Retain a bounded EGL damage history.
use super::render::Bounds;
use smithay::reexports::winit::{
    raw_window_handle::{HasWindowHandle, RawWindowHandle},
    window::Window,
};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Frames {
    pub full: bool,
    last_swap: Option<Instant>,
    pending: bool,
    ready: bool,
    history: [Option<Bounds>; 3],
}

impl Frames {
    // Wayland throttles request_redraw through the callback armed by
    // Smithay on submit. X11 lacks that handshake and disables swap sync.
    pub fn request(&mut self, window: &Window) -> Option<Duration> {
        if !self.pending {
            if let Some(last) = self.last_swap
                && !matches!(
                    window.window_handle().map(|h| h.as_raw()),
                    Ok(RawWindowHandle::Wayland(_))
                )
            {
                let rate = window
                    .current_monitor()
                    .and_then(|m| m.refresh_rate_millihertz())
                    .filter(|r| *r > 0)
                    .unwrap_or(30_000);
                let period = Duration::from_secs_f64(1000. / f64::from(rate));
                if let Some(remaining) = period.checked_sub(last.elapsed()) {
                    return Some(remaining);
                }
            }
            self.pending = true;
            window.request_redraw();
        }
        None
    }

    #[cfg(feature = "nested-fixture")]
    pub fn exposed(&self) -> bool {
        !self.pending
    }

    pub fn ready(&mut self) {
        // An unsolicited redraw can expose content previously obscured.
        self.full |= !self.pending;
        self.pending = false;
        self.ready = true;
    }

    pub fn take_ready(&mut self) -> bool {
        std::mem::take(&mut self.ready)
    }

    pub fn repaint(&self, full: Bounds, changed: Bounds, age: usize) -> Bounds {
        let Some(history) = age.checked_sub(1).and_then(|n| self.history.get(..n)) else {
            return full;
        };
        history
            .iter()
            .fold(changed, |rect, old| rect.merge(old.unwrap_or(full)))
    }

    pub fn submitted(&mut self, changed: Bounds) {
        self.last_swap = Some(Instant::now());
        if self.full {
            self.history.fill(None);
        }
        self.full = false;
        self.history.rotate_right(1);
        self.history[0] = Some(changed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn age_includes_missed_damage_and_falls_back_after_resize() {
        let mut frames = Frames::default();
        let full = Bounds::from_size((100, 100).into());
        let a = Bounds::new((0, 0).into(), (10, 10).into());
        let b = Bounds::new((20, 20).into(), (10, 10).into());
        assert_eq!(frames.repaint(full, b, 0), full);
        assert_eq!(frames.repaint(full, b, 2), full);
        frames.submitted(a);
        assert_eq!(frames.repaint(full, b, 1), b);
        assert_eq!(frames.repaint(full, b, 2), a.merge(b));
        assert_eq!(frames.repaint(full, b, usize::MAX), full);
        frames.full = true;
        frames.submitted(full);
        assert_eq!(frames.repaint(full, b, 2), full);
        assert_eq!(frames.repaint(full, b, 3), full);
    }

    #[test]
    fn requested_redraw_is_consumed_once_and_exposure_invalidates() {
        let mut frames = Frames {
            pending: true,
            ..Default::default()
        };
        frames.ready();
        assert!(!frames.full);
        assert!(frames.take_ready());
        assert!(!frames.take_ready());
        frames.ready();
        assert!(frames.full);
    }
}
