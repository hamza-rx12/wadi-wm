//! Logical pixels: sizes, rectangles and the place of a window.
use super::WindowId;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Size {
    /// Thousandths of the work area, allowing two half widths plus one gap.
    Ratio(u16),
    Pixels(i32),
}

impl Size {
    /// Logical pixels, from one to what is available. The gap lies between
    /// two windows, so two halves and their gap fill the space exactly.
    #[inline]
    pub fn resolve(self, available: i64, gap: i64) -> i64 {
        match self {
            Self::Ratio(parts) => (available + gap) * i64::from(parts) / 1000 - gap,
            Self::Pixels(px) => i64::from(px),
        }
        .clamp(1, available.max(1))
    }
}

/// Preferred content dimensions in logical pixels. A zero bound is absent.
/// These are client hints, independent of a user's preferred outer size.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SizeHints {
    pub min_width: i32,
    pub min_height: i32,
    pub max_width: i32,
    pub max_height: i32,
    /// The size that the app chose for its first frame. Zero is unknown.
    pub width: i32,
    pub height: i32,
}

impl SizeHints {
    /// The outer size that shows the app as it chose.
    #[inline]
    pub fn preferred(self, border: i32) -> Option<(i32, i32)> {
        let outer = |size: i32| (size > 0).then(|| size.saturating_add(2 * border.max(0)));
        outer(self.width).zip(outer(self.height))
    }

    /// Fit a border-inclusive size into a nonempty work area. If the minimum
    /// cannot fit, the work area wins. Inconsistent upper bounds must never
    /// make clamping panic.
    #[inline]
    pub fn fit(self, width: i32, height: i32, area: Rect, border: i32) -> (i32, i32) {
        let limit = area.width.min(area.height).max(1);
        let edges = 2 * border.clamp(0, (limit - 1) / 2);
        let floor = |size: i32, min: i32, available: i32| {
            let lower = if min > 0 {
                min.saturating_add(edges)
            } else {
                1
            };
            size.max(lower).min(available.max(1))
        };
        let width = floor(width, self.min_width, area.width);
        let height = floor(height, self.min_height, area.height);
        // A very small rectangle reduces the border on both axes. Compute
        // the effective border before enforcing the maximum content size.
        let edges = 2 * (edges / 2).min((width.min(height) - 1) / 2);
        let ceiling = |size: i32, min: i32, max: i32| {
            if max > 0 {
                size.min(max.max(min).saturating_add(edges))
            } else {
                size
            }
        };
        (
            ceiling(width, self.min_width, self.max_width),
            ceiling(height, self.min_height, self.max_height),
        )
    }
}

/// Global logical coordinates, except when explicitly used for a local clip.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Rect {
    /// Return the shared positive area. Protocol origins and lengths fit in
    /// i32 independently, but their sums can exceed the coordinate range.
    pub fn intersection(self, other: Self) -> Option<Self> {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        let right = |r: Self| i64::from(r.x) + i64::from(r.width);
        let bottom = |r: Self| i64::from(r.y) + i64::from(r.height);
        let width = right(self).min(right(other)) - i64::from(x);
        let height = bottom(self).min(bottom(other)) - i64::from(y);
        if width <= 0 || height <= 0 {
            return None;
        }
        // A positive intersection is at most as large as either rectangle.
        Some(Self {
            x,
            y,
            width: width as i32,
            height: height as i32,
        })
    }
}

/// The place of a single window. Width and height are the proposed content
/// size. Call [Slot::frame] with the client's reply.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Slot {
    pub id: WindowId,
    /// Lies above the other windows instead of beside them. It casts its shadow
    /// on them, and its edges can be grabbed from outside.
    pub raised: bool,
    /// Fills its area on request. The app then leaves out its round corners.
    pub maximized: bool,
    pub width: i32,
    pub height: i32,
    pub border: i32,
    // A window can lie far beyond the protocol's coordinate space. Sums wrap
    // around at the ends of i64 instead of panicking. That is still far outside
    // i32, where a window is hidden.
    x: i64,
    y: i64,
    area: Rect,
}

/// One visible placement. The origin is global. The clip is relative to the
/// content origin, so its left and top can be negative to include a border.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Frame {
    pub x: i32,
    pub y: i32,
    pub clip: Rect,
    pub content_width: i32,
    pub content_height: i32,
}

impl Slot {
    /// A global, border-inclusive target. Offscreen placement is allowed.
    pub fn new(id: WindowId, area: Rect, outer: Rect, border: i32, raised: bool) -> Option<Self> {
        let edges = border.checked_mul(2)?;
        if border < 0 || outer.width <= edges || outer.height <= edges {
            return None;
        }
        outer.x.checked_add(outer.width)?;
        outer.y.checked_add(outer.height)?;
        Some(Self {
            id,
            area,
            raised,
            maximized: false,
            border,
            x: i64::from(outer.x) + i64::from(border),
            y: i64::from(outer.y) + i64::from(border),
            width: outer.width - edges,
            height: outer.height - edges,
        })
    }

    /// Place a window by its global outer corner and its outer size, however
    /// far away it is. The border shrinks if it leaves no room for content.
    #[inline]
    pub fn at(
        id: WindowId,
        area: Rect,
        (x, y): (i64, i64),
        (width, height): (i32, i32),
        border: i32,
        raised: bool,
    ) -> Self {
        let room = (width.min(height).saturating_sub(1)) / 2;
        let border = border.min(room).max(0);
        Self {
            id,
            area,
            raised,
            maximized: false,
            border,
            x: x.wrapping_add(i64::from(border)),
            y: y.wrapping_add(i64::from(border)),
            width: width - 2 * border,
            height: height - 2 * border,
        }
    }

    /// The global corner of the content, inside the border.
    pub fn origin(self) -> (i64, i64) {
        (self.x, self.y)
    }

    /// The same window with its content elsewhere.
    pub fn with_origin(self, (x, y): (i64, i64)) -> Self {
        Self { x, y, ..self }
    }

    /// The same window, clipped by another area.
    pub fn with_area(self, area: Rect) -> Self {
        Self { area, ..self }
    }

    /// Global border-inclusive bounds, when representable as a logical rectangle.
    pub fn outer_rect(self) -> Option<Rect> {
        self.valid().then_some(())?;
        let border = i64::from(self.border);
        Some(Rect {
            x: self.x.wrapping_sub(border).try_into().ok()?,
            y: self.y.wrapping_sub(border).try_into().ok()?,
            width: self.width + 2 * self.border,
            height: self.height + 2 * self.border,
        })
    }

    pub fn work_area(self) -> Rect {
        self.area
    }

    pub(crate) fn valid(self) -> bool {
        self.border >= 0
            && self.width > 0
            && self.height > 0
            && self
                .border
                .checked_mul(2)
                .and_then(|edges| self.width.max(self.height).checked_add(edges))
                .is_some()
    }

    /// The work area that clips this slot.
    pub fn area(self) -> Rect {
        self.area
    }

    /// Border-inclusive rectangle relative to the work area.
    pub fn local_rect(self) -> Option<Rect> {
        if !self.valid() {
            return None;
        }
        let corner = |at: i32| i64::from(at) + i64::from(self.border);
        Some(Rect {
            x: self.x.wrapping_sub(corner(self.area.x)).try_into().ok()?,
            y: self.y.wrapping_sub(corner(self.area.y)).try_into().ok()?,
            width: self.width + 2 * self.border,
            height: self.height + 2 * self.border,
        })
    }

    #[inline]
    fn fit(self, actual: (i32, i32)) -> Option<(i64, i64, i32, i32)> {
        let w = self.width.min(actual.0);
        let h = self.height.min(actual.1);
        (w > 0 && h > 0).then(|| {
            let x = self.x.wrapping_add(i64::from((self.width - w) / 2));
            let y = self.y.wrapping_add(i64::from((self.height - h) / 2));
            (x, y, w, h)
        })
    }

    /// The content of [Slot::frame] without a clip, also outside the area.
    pub fn content(self, actual: (i32, i32)) -> Option<Rect> {
        let (x, y, width, height) = self.fit(actual)?;
        Some(Rect {
            x: x.try_into().ok()?,
            y: y.try_into().ok()?,
            width,
            height,
        })
    }

    /// Fit the client's actual content into a stable slot. The outer clip
    /// includes borders and is relative to the content origin. An empty
    /// intersection must be hidden, since a zero clip would disable clipping.
    #[inline]
    pub fn frame(self, actual: (i32, i32)) -> Option<Frame> {
        let (x, y, w, h) = self.fit(actual)?;
        let border = i64::from(self.border);
        let dx = i64::from(self.area.x).wrapping_sub(x);
        let dy = i64::from(self.area.y).wrapping_sub(y);
        let left = dx.max(-border);
        let top = dy.max(-border);
        let end = |start: i64, length: i32| start.wrapping_add(i64::from(length));
        let right = end(dx, self.area.width).min(i64::from(w) + border);
        let bottom = end(dy, self.area.height).min(i64::from(h) + border);
        if right <= left || bottom <= top {
            return None;
        }
        Some(Frame {
            x: x.try_into().ok()?,
            y: y.try_into().ok()?,
            clip: Rect {
                x: left as i32,
                y: top as i32,
                width: (right - left) as i32,
                height: (bottom - top) as i32,
            },
            content_width: w,
            content_height: h,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Rect = Rect {
        x: -100,
        y: 40,
        width: 1000,
        height: 700,
    };

    #[test]
    fn a_size_takes_its_share_and_at_least_a_pixel_even_without_space() {
        let half = Size::Ratio(500);
        assert_eq!(half.resolve(1010, 10), 500);
        assert_eq!(Size::Pixels(300).resolve(1010, 10), 300);
        for size in [half, Size::Pixels(i32::MIN), Size::Pixels(i32::MAX)] {
            assert!((1..=7).contains(&size.resolve(7, 10)));
            assert_eq!(size.resolve(0, 0), 1);
            assert_eq!(size.resolve(-20, 5), 1);
        }
    }

    #[test]
    fn a_slot_beyond_the_range_of_i32_stays_hidden_until_it_returns() {
        let far = 1 << 40;
        let slot = Slot::at(WindowId(1), AREA, (far, -far), (300, 200), 2, false);
        assert_eq!(slot.origin(), (far + 2, 2 - far));
        assert_eq!((slot.width, slot.height), (296, 196));
        assert_eq!(slot.outer_rect(), None);
        assert_eq!(slot.frame((296, 196)), None);
        let outer = Rect {
            width: 300,
            height: 200,
            ..AREA
        };
        let near = Slot::new(WindowId(1), AREA, outer, 2, false).unwrap();
        assert_eq!(slot.with_origin(near.origin()), near);
    }

    #[test]
    fn a_slot_at_the_end_of_i64_is_hidden_and_never_panics() {
        let ends = [i64::MIN, i64::MIN + 1, i64::MAX - 1, i64::MAX];
        for corner in [i32::MIN, 0, i32::MAX] {
            let area = Rect {
                x: corner,
                y: corner,
                ..AREA
            };
            let near = (i64::from(corner), i64::from(corner));
            for place in ends
                .iter()
                .flat_map(|&e| [(e, near.1), (near.0, e), (e, e)])
            {
                let slot = |at| Slot::at(WindowId(1), area, at, (300, 200), 2, false);
                for slot in [slot(place), slot(near).with_origin(place)] {
                    for actual in [(296, 196), (1, 1)] {
                        assert_eq!(slot.frame(actual), None);
                        assert_eq!(slot.content(actual), None);
                    }
                    assert_eq!((slot.outer_rect(), slot.local_rect()), (None, None));
                }
            }
        }
    }

    #[test]
    fn a_border_leaves_room_for_content_and_a_wrong_size_never_panics() {
        let slot = |size, border| Slot::at(WindowId(1), AREA, (0, 0), size, border, true);
        for (size, border) in [((1, 50), 0), ((2, 50), 0), ((50, 3), 1), ((6, 50), 2)] {
            let slot = slot(size, i32::MAX);
            assert_eq!(slot.border, border);
            assert!(slot.valid());
        }
        assert_eq!(slot((50, 50), -7).border, 0);
        // The engine refuses these.
        for size in [(0, 5), (5, -1), (i32::MIN, i32::MAX)] {
            assert!(!slot(size, 4).valid());
        }
    }
}
