//! Ordered columns with remembered row focus and an independent viewport.
mod geometry;
pub mod motion;
use crate::wm::state::{Reader, put, put_signed};
pub use geometry::{Frame, Options, Rect, Size, SizeHints, Slot};

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct WindowId(pub u64);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Debug, Clone)]
struct Row {
    id: WindowId,
    height: Option<Size>,
}

#[derive(Debug, Clone)]
struct Column {
    rows: Vec<Row>,
    active: usize,
    width: Option<Size>,
}

/// A row in transit keeps its column's preferred width. Resolved geometry
/// belongs to the source output and must never become a size preference.
pub(crate) struct DetachedTile {
    row: Row,
    width: Option<Size>,
}

/// Empty collections have cursor zero. Every column contains at least one
/// window and its cursor stays valid even when another column has focus.
#[derive(Debug, Default, Clone)]
pub struct Workspace {
    columns: Vec<Column>,
    active: usize,
    offset: i64,
}

fn neighbor(index: usize, len: usize, direction: Direction) -> Option<usize> {
    match direction {
        Direction::Left | Direction::Up => index.checked_sub(1),
        Direction::Right | Direction::Down => (index + 1 < len).then_some(index + 1),
    }
}

pub(crate) fn save_size(size: Option<Size>, out: &mut Vec<u8>) {
    match size {
        None => put(out, 0),
        Some(Size::Ratio(n)) => {
            put(out, 1);
            put(out, n.into());
        }
        Some(Size::Pixels(n)) => {
            put(out, 2);
            put_signed(out, n.into());
        }
    }
}

pub(crate) fn read_size(from: &mut Reader) -> Option<Option<Size>> {
    Some(match from.number()? {
        0 => None,
        1 => Some(Size::Ratio(from.number()?.try_into().ok()?)),
        2 => Some(Size::Pixels(from.signed()?.try_into().ok()?)),
        _ => return None,
    })
}

fn after_removal(active: usize, removed: usize, len: usize) -> usize {
    if removed < active {
        active - 1
    } else {
        active.min(len.saturating_sub(1))
    }
}

impl Workspace {
    pub(crate) fn save(&self, out: &mut Vec<u8>) {
        put(out, self.columns.len() as u64);
        for col in &self.columns {
            put(out, col.rows.len() as u64);
            put(out, col.active as u64);
            save_size(col.width, out);
            for row in &col.rows {
                put(out, row.id.0);
                save_size(row.height, out);
            }
        }
        put(out, self.active as u64);
        put_signed(out, self.offset);
    }

    /// The caller still has to compare the windows with the live ones.
    pub(crate) fn read(from: &mut Reader) -> Option<Self> {
        let mut columns = Vec::new();
        for _ in 0..from.count()? {
            let count = from.count()?;
            let active = from.number()? as usize;
            let width = read_size(from)?;
            let mut rows = Vec::new();
            for _ in 0..count {
                rows.push(Row {
                    id: WindowId(from.number()?),
                    height: read_size(from)?,
                });
            }
            if active >= count {
                return None;
            }
            columns.push(Column {
                rows,
                active,
                width,
            });
        }
        let active = from.number()? as usize;
        let offset = from.signed()?;
        // Far beyond any strip, yet safe to add widths to.
        if active >= columns.len().max(1) || offset.unsigned_abs() > 1 << 48 {
            return None;
        }
        Some(Self {
            columns,
            active,
            offset,
        })
    }

    pub fn focused(&self) -> Option<WindowId> {
        let column = self.columns.get(self.active)?;
        Some(column.rows[column.active].id)
    }

    pub fn windows(&self) -> impl Iterator<Item = WindowId> + '_ {
        self.columns
            .iter()
            .flat_map(|column| column.rows.iter().map(|row| row.id))
    }

    fn locate(&self, id: WindowId) -> Option<(usize, usize)> {
        self.columns
            .iter()
            .enumerate()
            .find_map(|(i, col)| col.rows.iter().position(|row| row.id == id).map(|j| (i, j)))
    }

    /// Open immediately to the right. Duplicate notifications are harmless.
    pub fn insert(&mut self, id: WindowId) -> bool {
        if self.locate(id).is_some() {
            return false;
        }
        self.attach(DetachedTile {
            row: Row { id, height: None },
            width: None,
        });
        true
    }

    pub(crate) fn attach(&mut self, tile: DetachedTile) {
        self.active = (self.active + 1).min(self.columns.len());
        self.columns.insert(
            self.active,
            Column {
                rows: vec![tile.row],
                active: 0,
                width: tile.width,
            },
        );
    }

    pub fn remove(&mut self, id: WindowId) -> bool {
        self.detach(id).is_some()
    }

    pub(crate) fn detach(&mut self, id: WindowId) -> Option<DetachedTile> {
        let (i, j) = self.locate(id)?;
        let col = &mut self.columns[i];
        let tile = DetachedTile {
            row: col.rows.remove(j),
            width: col.width,
        };
        if col.rows.is_empty() {
            self.columns.remove(i);
            self.active = after_removal(self.active, i, self.columns.len());
            if self.columns.is_empty() {
                self.offset = 0;
            }
        } else {
            col.active = after_removal(col.active, j, col.rows.len());
        }
        Some(tile)
    }

    pub fn focus(&mut self, id: WindowId) -> bool {
        let Some((i, j)) = self.locate(id) else {
            return false;
        };
        let changed = self.focused() != Some(id);
        self.active = i;
        self.columns[i].active = j;
        changed
    }

    pub fn navigate(&mut self, direction: Direction) -> bool {
        let len = self.columns.len();
        let Some(col) = self.columns.get_mut(self.active) else {
            return false;
        };
        let (cursor, count) = match direction {
            Direction::Left | Direction::Right => (&mut self.active, len),
            Direction::Up | Direction::Down => (&mut col.active, col.rows.len()),
        };
        let Some(next) = neighbor(*cursor, count, direction) else {
            return false;
        };
        *cursor = next;
        true
    }

    /// Move a column horizontally or reorder a row vertically, keeping focus.
    pub fn shift(&mut self, direction: Direction) -> bool {
        let previous = self.active;
        let row = self.columns.get(previous).map_or(0, |col| col.active);
        if !self.navigate(direction) {
            return false;
        }
        match direction {
            Direction::Left | Direction::Right => self.columns.swap(previous, self.active),
            Direction::Up | Direction::Down => {
                let col = &mut self.columns[previous];
                col.rows.swap(row, col.active);
            }
        }
        true
    }

    /// Move the focused window below the selected row in the column to its left.
    pub fn stack_left(&mut self) -> bool {
        let Some(left) = self.active.checked_sub(1) else {
            return false;
        };
        let Some(tile) = self.focused().and_then(|id| self.detach(id)) else {
            return false;
        };
        let col = &mut self.columns[left];
        col.active += 1;
        col.rows.insert(col.active, tile.row);
        self.active = left;
        true
    }

    pub fn split_right(&mut self) -> bool {
        let Some(id) = self.focused() else {
            return false;
        };
        if self.columns[self.active].rows.len() == 1 {
            return false;
        }
        self.remove(id);
        self.insert(id)
    }

    /// A lone tile joins the neighboring column. A stacked tile becomes
    /// its own column on the requested side. Both operations retain focus.
    pub fn stack_or_split(&mut self, side: Direction) -> bool {
        use Direction::*;
        let Some(column) = self.columns.get(self.active) else {
            return false;
        };
        // Moving a single-row column across its neighbor first lets either
        // direction use the same insertion and row selection rules.
        match (side, column.rows.len() == 1) {
            (Left, true) => self.stack_left(),
            (Right, true) => self.shift(Right) && self.stack_left(),
            (Left, false) => self.split_right() && self.shift(Left),
            (Right, false) => self.split_right(),
            (Up | Down, _) => false,
        }
    }

    pub fn set_height(&mut self, height: Option<Size>) -> bool {
        let Some(col) = self.columns.get_mut(self.active) else {
            return false;
        };
        let preference = &mut col.rows[col.active].height;
        let changed = *preference != height;
        *preference = height;
        changed
    }

    pub fn set_width(&mut self, width: Option<Size>) -> bool {
        let Some(col) = self.columns.get_mut(self.active) else {
            return false;
        };
        let changed = col.width != width;
        col.width = width;
        changed
    }
}
