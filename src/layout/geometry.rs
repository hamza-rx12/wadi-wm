use super::{WindowId, Workspace};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Size {
    /// Thousandths of the work area, allowing two half widths plus one gap.
    Ratio(u16),
    Pixels(i32),
}

impl Size {
    pub(crate) fn resolve(self, available: i64, gap: i64) -> i64 {
        match self {
            Self::Ratio(parts) => (available + gap) * i64::from(parts) / 1000 - gap,
            Self::Pixels(px) => i64::from(px),
        }
        .clamp(1, available)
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
    pub fn preferred(self, border: i32) -> Option<(i32, i32)> {
        let outer = |size: i32| (size > 0).then(|| size.saturating_add(2 * border.max(0)));
        outer(self.width).zip(outer(self.height))
    }

    /// Fit a floating window's border-inclusive size into a nonempty work
    /// area. If the minimum cannot fit, the work area wins. Inconsistent
    /// upper bounds must never make clamping panic.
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Options {
    pub gap: i32,
    pub margin: i32,
    pub border: i32,
    pub width: Size,
    pub center: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            gap: 10,
            margin: 10,
            border: 2,
            width: Size::Ratio(500),
            center: false,
        }
    }
}

impl Options {
    /// Return the outer margin, usable strip width and inter-column gap for
    /// a nonempty area. The same rounding applies to layout and preset steps.
    fn strip(self, area: Rect) -> (i64, i64, i64) {
        let margin = i64::from(self.margin.clamp(0, (area.width.min(area.height) - 1) / 2));
        let width = i64::from(area.width) - 2 * margin;
        let gap = i64::from(self.gap.max(0)).min(width - 1);
        (margin, width, gap)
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

/// A target for a single window in an arranged workspace. Width and height
/// are the proposed content size. Call [Slot::frame] with the client's reply.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Slot {
    pub id: WindowId,
    pub floating: bool,
    /// Fills its area on request. The app then leaves out its round corners.
    pub maximized: bool,
    pub width: i32,
    pub height: i32,
    pub border: i32,
    // A long strip can extend beyond the protocol's coordinate space.
    pub(super) x: i64,
    pub(super) y: i64,
    pub(super) area: Rect,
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
    pub fn new(id: WindowId, area: Rect, outer: Rect, border: i32, floating: bool) -> Option<Self> {
        let edges = border.checked_mul(2)?;
        if border < 0 || outer.width <= edges || outer.height <= edges {
            return None;
        }
        outer.x.checked_add(outer.width)?;
        outer.y.checked_add(outer.height)?;
        Some(Self {
            id,
            area,
            floating,
            maximized: false,
            border,
            x: i64::from(outer.x) + i64::from(border),
            y: i64::from(outer.y) + i64::from(border),
            width: outer.width - edges,
            height: outer.height - edges,
        })
    }

    /// Global border-inclusive bounds, when representable as a logical rectangle.
    pub fn outer_rect(self) -> Option<Rect> {
        self.valid().then_some(())?;
        Some(Rect {
            x: (self.x - i64::from(self.border)).try_into().ok()?,
            y: (self.y - i64::from(self.border)).try_into().ok()?,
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

    /// Step to a wider or narrower column, wrapping at the ends. Presets
    /// are increasing ratios in thousandths. Compare resolved slot widths
    /// so manual resizes and client size rounding need no separate cursor.
    pub fn width_preset(self, options: Options, presets: &[u16], forward: bool) -> Option<Size> {
        if self.floating {
            return None;
        }
        let (_, width, gap) = options.strip(self.area);
        let outer = i64::from(self.width) + 2 * i64::from(self.border);
        let resolve = |&ratio: &u16| Size::Ratio(ratio).resolve(width, gap);
        let index = if forward {
            presets.partition_point(|ratio| resolve(ratio) <= outer)
        } else {
            presets.partition_point(|ratio| resolve(ratio) < outer)
        };
        let target = if forward {
            presets.get(index).or_else(|| presets.first())
        } else {
            presets[..index].last().or_else(|| presets.last())
        }?;
        (resolve(target) != outer).then_some(Size::Ratio(*target))
    }

    pub(crate) fn floating(id: WindowId, area: Rect, rect: Rect, border: i32) -> Self {
        let border = border.clamp(0, (rect.width.min(rect.height) - 1) / 2);
        Self {
            id,
            floating: true,
            maximized: false,
            area,
            border,
            width: rect.width - 2 * border,
            height: rect.height - 2 * border,
            x: i64::from(area.x) + i64::from(rect.x + border),
            y: i64::from(area.y) + i64::from(rect.y + border),
        }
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
        Some(Rect {
            x: (self.x - i64::from(self.area.x) - i64::from(self.border))
                .try_into()
                .ok()?,
            y: (self.y - i64::from(self.area.y) - i64::from(self.border))
                .try_into()
                .ok()?,
            width: self.width + 2 * self.border,
            height: self.height + 2 * self.border,
        })
    }

    fn fit(self, actual: (i32, i32)) -> Option<(i64, i64, i32, i32)> {
        let w = self.width.min(actual.0);
        let h = self.height.min(actual.1);
        (w > 0 && h > 0).then(|| {
            let x = self.x + i64::from((self.width - w) / 2);
            let y = self.y + i64::from((self.height - h) / 2);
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
    pub fn frame(self, actual: (i32, i32)) -> Option<Frame> {
        let (x, y, w, h) = self.fit(actual)?;
        let border = i64::from(self.border);
        let dx = i64::from(self.area.x) - x;
        let dy = i64::from(self.area.y) - y;
        let left = dx.max(-border);
        let top = dy.max(-border);
        let right = (dx + i64::from(self.area.width)).min(i64::from(w) + border);
        let bottom = (dy + i64::from(self.area.height)).min(i64::from(h) + border);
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

impl Workspace {
    /// Emit proposals for all rows, including those outside the viewport.
    /// Callers can reuse storage or consume slots directly.
    pub fn arrange(&mut self, area: Rect, options: Options, mut emit: impl FnMut(Slot)) {
        if area.width <= 0 || area.height <= 0 || self.columns.is_empty() {
            return;
        }
        let (margin, width, gap) = options.strip(area);
        let height = i64::from(area.height) - 2 * margin;
        let resolve = |size: Option<Size>| size.unwrap_or(options.width).resolve(width, gap);
        let mut total = 0;
        let mut left = 0;
        for (i, col) in self.columns.iter().enumerate() {
            if i == self.active {
                left = total;
            }
            total += resolve(col.width) + gap;
        }
        let active_width = resolve(self.columns[self.active].width);
        self.offset = if options.center {
            left - (width - active_width) / 2
        } else {
            self.offset
                .clamp(left + active_width - width, left)
                .clamp(0, (total - gap - width).max(0))
        };

        let mut x = i64::from(area.x) + margin - self.offset;
        for col in &self.columns {
            let w = resolve(col.width);
            let count = col.rows.len() as i64;
            // If there are more rows than pixels, scroll vertically just enough
            // to keep the selected row reachable instead of emitting zero sizes.
            let row_gap = gap.min((height - count).max(0) / (count - 1).max(1));
            let usable = (height - row_gap * (count - 1)).max(count);
            let overflow = (col.active as i64 + 1 - height).max(0);
            let mut y = i64::from(area.y) + margin - overflow;
            // Reserve one pixel per row. Fixed preferences share any shortage
            // proportionally. Unspecified rows divide the remaining pixels.
            let extra = |size: Size| size.resolve(height, row_gap) - 1;
            let mut fixed = 0;
            let mut auto = 0;
            for row in &col.rows {
                if let Some(size) = row.height {
                    fixed += extra(size);
                } else {
                    auto += 1;
                }
            }
            let budget = usable - count;
            let mut remaining = (budget - fixed).max(0);
            let mut carry = 0;
            for row in &col.rows {
                let id = row.id;
                let h = 1 + match row.height {
                    Some(size) if fixed > budget => {
                        let scaled = i128::from(extra(size)) * i128::from(budget) + carry;
                        carry = scaled % i128::from(fixed);
                        (scaled / i128::from(fixed)) as i64
                    }
                    Some(size) => extra(size),
                    None => {
                        let share = (remaining + auto - 1) / auto;
                        remaining -= share;
                        auto -= 1;
                        share
                    }
                };
                let b = i64::from(options.border.max(0)).min((w.min(h) - 1) / 2);
                emit(Slot {
                    id,
                    maximized: false,
                    floating: false,
                    area,
                    x: x + b,
                    y: y + b,
                    width: (w - 2 * b) as i32,
                    height: (h - 2 * b) as i32,
                    border: b as i32,
                });
                y += h + row_gap;
            }
            x += w + gap;
        }
    }
}
