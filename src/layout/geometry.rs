use super::Workspace;
use wadi_engine::{Rect, Size, Slot};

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

    /// Step to a wider or narrower column, wrapping at the ends. Presets
    /// are increasing ratios in thousandths. Compare resolved slot widths
    /// so manual resizes and client size rounding need no separate cursor.
    pub fn width_preset(self, slot: Slot, presets: &[u16], forward: bool) -> Option<Size> {
        if slot.floating {
            return None;
        }
        let (_, width, gap) = self.strip(slot.work_area());
        let outer = i64::from(slot.width) + 2 * i64::from(slot.border);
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
                let size = (w as i32, h as i32);
                emit(Slot::at(id, area, (x, y), size, options.border, false));
                y += h + row_gap;
            }
            x += w + gap;
        }
    }
}
