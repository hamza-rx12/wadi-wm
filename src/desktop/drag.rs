//! Semantic drags use a stable target and cumulative deltas.
use super::*;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Edges {
    pub left: bool,
    pub right: bool,
    pub top: bool,
    pub bottom: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DragKind {
    Move,
    Resize(Edges),
}

#[derive(Debug, Clone)]
pub struct Drag {
    pub(super) id: WindowId,
    kind: DragKind,
    output: Option<OutputId>,
    number: u32,
    original: Option<Rect>,
}

impl Desktop {
    /// The host supplies the last submitted sample, never a prediction
    /// for the instant at which the button event happens to be dispatched.
    pub fn begin_drag(&mut self, slot: Slot, moving: bool, kind: DragKind) -> Option<(Drag, bool)> {
        let original = slot.local_rect()?;
        let mut changed = self.focus(slot.id);
        if self.focused() != Some(slot.id) {
            return None;
        }
        if moving && slot.floating {
            self.set_position(original.x, original.y);
        }
        if kind == DragKind::Move && !slot.floating {
            self.toggle_floating();
            self.set_width(Some(Size::Pixels(original.width)));
            self.set_height(Some(Size::Pixels(original.height)));
            self.set_position(original.x, original.y);
            changed = true;
        }
        Some((
            Drag {
                id: slot.id,
                kind,
                output: self.active_output(),
                number: self.number(),
                original: None,
            },
            changed || moving,
        ))
    }

    pub fn drag_valid(&self, drag: &Drag) -> bool {
        self.focused() == Some(drag.id)
            && self.active_output() == drag.output
            && self.number() == drag.number
    }

    /// Detaching can constrain a clipped tile to the work area. Anchor to
    /// that resulting slot once and retain it until release.
    pub fn drag_motion(
        &mut self,
        drag: &mut Drag,
        slot: Slot,
        delta: (i32, i32),
        area: Option<Rect>,
        hints: SizeHints,
        border: i32,
    ) -> bool {
        if slot.id != drag.id || !self.drag_valid(drag) {
            return false;
        }
        let Some(r) = drag.original.or_else(|| slot.local_rect()) else {
            return false;
        };
        drag.original = Some(r);
        let (dx, dy) = delta;
        match drag.kind {
            DragKind::Move => self.set_position(r.x.saturating_add(dx), r.y.saturating_add(dy)),
            DragKind::Resize(edges) => {
                let bounds = if slot.floating {
                    let Some(area) = area else { return false };
                    Some((area, hints, border))
                } else {
                    None
                };
                let rect = resize_rect(r, edges, dx, dy, bounds);
                if slot.floating && slot.local_rect() == Some(rect) {
                    return false;
                }
                let mut changed = false;
                if edges.left || edges.right {
                    changed |= self.set_width(Some(Size::Pixels(rect.width)));
                }
                if edges.top || edges.bottom {
                    changed |= self.set_height(Some(Size::Pixels(rect.height)));
                }
                changed | self.set_position(rect.x, rect.y)
            }
        }
    }
}

/// Move the dragged edges of an outer rectangle by a cumulative delta. The
/// opposite edges stay in place. With bounds, the result also fits the work
/// area and the size hints.
pub fn resize_rect(
    original: Rect,
    edges: Edges,
    dx: i32,
    dy: i32,
    floating: Option<(Rect, SizeHints, i32)>,
) -> Rect {
    let mut rect = original;
    if edges.left {
        rect.width = original.width.saturating_sub(dx).max(32);
    } else if edges.right {
        rect.width = original.width.saturating_add(dx).max(32);
    }
    if edges.top {
        rect.height = original.height.saturating_sub(dy).max(32);
    } else if edges.bottom {
        rect.height = original.height.saturating_add(dy).max(32);
    }
    if let Some((mut area, hints, border)) = floating {
        // Keep the opposite edge anchored even when the pointer goes past
        // a size limit or the work area boundary. Origins are output-local.
        area.width = if edges.left {
            original.x.saturating_add(original.width).min(area.width)
        } else {
            area.width.saturating_sub(original.x)
        };
        area.height = if edges.top {
            original.y.saturating_add(original.height).min(area.height)
        } else {
            area.height.saturating_sub(original.y)
        };
        (rect.width, rect.height) = hints.fit(rect.width, rect.height, area, border);
    }
    if edges.left {
        rect.x = original.x.saturating_add(original.width - rect.width);
    }
    if edges.top {
        rect.y = original.y.saturating_add(original.height - rect.height);
    }
    rect
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn leading_edge_keeps_opposite_side_fixed_even_at_minimum() {
        let original = Rect {
            x: 100,
            y: 80,
            width: 200,
            height: 180,
        };
        let horizontal = |edges, dx| {
            let r = resize_rect(original, edges, dx, 0, None);
            (r.x, r.width)
        };
        assert_eq!(
            horizontal(
                Edges {
                    left: true,
                    ..Default::default()
                },
                40
            ),
            (140, 160)
        );
        assert_eq!(
            horizontal(
                Edges {
                    left: true,
                    ..Default::default()
                },
                i32::MAX
            ),
            (268, 32)
        );
        assert_eq!(
            horizontal(
                Edges {
                    right: true,
                    ..Default::default()
                },
                -20
            ),
            (100, 180)
        );

        let area = Rect {
            x: -400,
            y: 0,
            width: 400,
            height: 300,
        };
        let hints = SizeHints {
            min_width: 160,
            min_height: 100,
            max_width: 220,
            max_height: 0,
            ..SizeHints::default()
        };
        let drag =
            |edges, delta| resize_rect(original, edges, delta, delta, Some((area, hints, 2)));
        let edges = Edges {
            left: true,
            top: true,
            ..Default::default()
        };
        assert_eq!(
            drag(edges, i32::MAX),
            Rect {
                x: 136,
                y: 156,
                width: 164,
                height: 104
            }
        );
        assert_eq!(
            drag(edges, i32::MIN),
            Rect {
                x: 76,
                y: 0,
                width: 224,
                height: 260
            }
        );
        assert_eq!(
            drag(
                Edges {
                    right: true,
                    bottom: true,
                    ..Default::default()
                },
                i32::MAX
            ),
            Rect {
                width: 224,
                height: 220,
                ..original
            }
        );
    }
}
