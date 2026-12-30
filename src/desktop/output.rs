use super::{Desktop, Direction, Rect};

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct OutputId(pub u64);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OutputAction {
    Focus,
    MoveWindow,
    MoveWorkspace,
}

/// Find the nearest output beyond the requested edge. Prefer screens with
/// overlap along the perpendicular axis. Fall back to diagonals without
/// wrapping. Ties favor aligned centers and then the oldest logical output.
pub fn neighboring_output(
    origin: Rect,
    direction: Direction,
    outputs: impl IntoIterator<Item = (OutputId, Rect)>,
) -> Option<OutputId> {
    use Direction::*;
    if origin.width <= 0 || origin.height <= 0 {
        return None;
    }
    // Project all four directions onto a positive axis so signed coordinates
    // and diagonals have the same ordering on every side of the origin.
    let project = |r: Rect| {
        let x = i64::from(r.x);
        let y = i64::from(r.y);
        let right = x + i64::from(r.width);
        let bottom = y + i64::from(r.height);
        match direction {
            Right => (x, right, y, bottom),
            Left => (-right, -x, y, bottom),
            Down => (y, bottom, x, right),
            Up => (-bottom, -y, x, right),
        }
    };
    let (_, edge, low, high) = project(origin);
    outputs
        .into_iter()
        .filter_map(|(id, area)| {
            let (near, _, start, end) = project(area);
            if area.width <= 0 || area.height <= 0 || near < edge {
                return None;
            }
            let separation = (start - high).max(low - end);
            // Squared distances between extreme i32 origins can exceed u64.
            let distance = i128::from(near - edge).pow(2) + i128::from(separation.max(0)).pow(2);
            let alignment = (start + end - low - high).abs();
            Some(((separation >= 0, distance, alignment, id.0), id))
        })
        .min_by_key(|(score, _)| *score)
        .map(|(_, id)| id)
}

impl Desktop {
    /// Visit outputs in connection order, wrapping after the last one.
    pub fn next_output(&mut self, action: OutputAction) -> bool {
        self.apply_output((self.active + 1) % self.screens.len(), action)
    }

    /// A target can disappear after input is queued. Validate it before
    /// detaching anything from the current workspace.
    pub fn switch_output(&mut self, target: OutputId, action: OutputAction) -> bool {
        let Some(index) = self.screens.iter().position(|s| s.output == Some(target)) else {
            return false;
        };
        self.apply_output(index, action)
    }

    fn apply_output(&mut self, index: usize, action: OutputAction) -> bool {
        if index == self.active {
            return false;
        }
        match action {
            OutputAction::Focus => self.switch_to(index, self.screens[index].number, false),
            OutputAction::MoveWindow => self.switch_to(index, self.screens[index].number, true),
            OutputAction::MoveWorkspace => {
                if self.focused().is_none() {
                    return false;
                }
                let number = self.number();
                let ws = std::mem::take(self.current());
                self.active = index;
                self.screens[index].accept(number, ws, true);
                true
            }
        }
    }
}
