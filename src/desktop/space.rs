//! A workspace spans the scrolling strip and an ordered floating layer.
use super::*;
use crate::{
    layout::{DetachedTile, read_size, save_size},
    wm::state::{Reader, put, put_signed},
};

pub(super) enum Transfer {
    Tiled(DetachedTile),
    Floating(Floating),
}

#[derive(Debug, Clone)]
pub(super) struct Floating {
    id: WindowId,
    position: Option<(i32, i32)>,
    width: Option<Size>,
    height: Option<Size>,
}

#[derive(Debug, Default, Clone)]
pub(super) struct Space {
    tiles: Workspace,
    floats: Vec<Floating>,
    float_focus: bool,
}

impl Space {
    pub fn save(&self, out: &mut Vec<u8>) {
        self.tiles.save(out);
        put(out, self.floats.len() as u64);
        for f in &self.floats {
            put(out, f.id.0);
            put(out, f.position.is_some().into());
            if let Some((x, y)) = f.position {
                put_signed(out, x.into());
                put_signed(out, y.into());
            }
            save_size(f.width, out);
            save_size(f.height, out);
        }
        put(out, self.float_focus.into());
    }

    pub fn read(from: &mut Reader) -> Option<Self> {
        let tiles = Workspace::read(from)?;
        let mut floats = Vec::new();
        for _ in 0..from.count()? {
            floats.push(Floating {
                id: WindowId(from.number()?),
                position: if from.flag()? {
                    let (x, y) = (from.signed()?, from.signed()?);
                    Some((x.try_into().ok()?, y.try_into().ok()?))
                } else {
                    None
                },
                width: read_size(from)?,
                height: read_size(from)?,
            });
        }
        let space = Self {
            tiles,
            floats,
            float_focus: from.flag()?,
        };
        // A space with windows always has a selected one.
        let empty = space.windows().next().is_none();
        (space.focused().is_none() == empty).then_some(space)
    }

    pub fn focused(&self) -> Option<WindowId> {
        if self.float_focus {
            self.floats.last().map(|f| f.id)
        } else {
            self.tiles.focused()
        }
    }

    pub fn windows(&self) -> impl Iterator<Item = WindowId> + '_ {
        self.tiles.windows().chain(self.floats.iter().map(|f| f.id))
    }

    pub fn insert(&mut self, id: WindowId) {
        self.tiles.insert(id);
        self.float_focus = false;
    }

    pub fn remove(&mut self, id: WindowId) -> bool {
        self.take(id).is_some()
    }

    pub fn take(&mut self, id: WindowId) -> Option<Transfer> {
        if let Some(i) = self.floats.iter().position(|f| f.id == id) {
            let window = self.floats.remove(i);
            self.float_focus &= !self.floats.is_empty();
            Some(Transfer::Floating(window))
        } else {
            let tile = self.tiles.detach(id)?;
            if self.tiles.focused().is_none() {
                self.float_focus = !self.floats.is_empty();
            }
            Some(Transfer::Tiled(tile))
        }
    }

    pub fn receive(&mut self, window: Transfer) {
        match window {
            Transfer::Floating(window) => self.add_float(window),
            Transfer::Tiled(tile) => {
                self.tiles.attach(tile);
                self.float_focus = false;
            }
        }
    }

    pub fn focus(&mut self, id: WindowId) -> bool {
        if let Some(i) = self.floats.iter().position(|f| f.id == id) {
            let window = self.floats.remove(i);
            self.add_float(window);
        } else if self.tiles.focused() == Some(id) || self.tiles.focus(id) {
            self.float_focus = false;
        } else {
            return false;
        }
        true
    }

    fn add_float(&mut self, window: Floating) {
        self.floats.push(window);
        self.float_focus = true;
    }

    pub fn insert_float(&mut self, id: WindowId) {
        self.add_float(Floating {
            id,
            position: None,
            width: None,
            height: None,
        });
    }

    pub fn selected_tiles(&mut self) -> Option<&mut Workspace> {
        (!self.float_focus).then_some(&mut self.tiles)
    }

    pub fn toggle_floating(&mut self) -> bool {
        let Some(id) = self.focused() else {
            return false;
        };
        let was_floating = self.float_focus;
        self.remove(id);
        if was_floating {
            self.insert(id);
        } else {
            self.insert_float(id);
        }
        true
    }

    pub fn switch_layer(&mut self) -> bool {
        if self.floats.is_empty() || self.tiles.focused().is_none() {
            return false;
        }
        self.float_focus = !self.float_focus;
        true
    }

    pub fn navigate(&mut self, dir: Direction) -> bool {
        if !self.float_focus {
            return self.tiles.navigate(dir);
        }
        if self.floats.len() < 2 {
            return false;
        }
        match dir {
            Direction::Left | Direction::Up => self.floats.rotate_right(1),
            Direction::Right | Direction::Down => self.floats.rotate_left(1),
        }
        true
    }

    pub fn set_position(&mut self, x: i32, y: i32) -> bool {
        if !self.float_focus {
            return false;
        }
        let Some(window) = self.floats.last_mut() else {
            return false;
        };
        let changed = window.position != Some((x, y));
        window.position = Some((x, y));
        changed
    }

    pub fn set_width(&mut self, width: Option<Size>) -> bool {
        if self.float_focus
            && let Some(window) = self.floats.last_mut()
        {
            let changed = window.width != width;
            window.width = width;
            return changed;
        }
        self.tiles.set_width(width)
    }

    pub fn set_height(&mut self, height: Option<Size>) -> bool {
        if self.float_focus
            && let Some(window) = self.floats.last_mut()
        {
            let changed = window.height != height;
            window.height = height;
            return changed;
        }
        self.tiles.set_height(height)
    }

    pub fn arrange(
        &mut self,
        area: Rect,
        options: Options,
        mut hints: impl FnMut(WindowId) -> SizeHints,
        mut emit: impl FnMut(Slot),
    ) {
        self.tiles.arrange(area, options, &mut emit);
        if area.width <= 0 || area.height <= 0 {
            return;
        }
        for f in &self.floats {
            // As the app opened, until the user or a rule asks for a size.
            let hints = hints(f.id);
            let (width, height) = hints.preferred(options.border).unzip();
            let resolve = |size: Option<Size>, own: Option<i32>, available: i32| match (size, own) {
                (None, Some(own)) => own,
                (size, _) => size
                    .unwrap_or(Size::Ratio(600))
                    .resolve(available.into(), 0) as i32,
            };
            let width = resolve(f.width, width, area.width);
            let height = resolve(f.height, height, area.height);
            let (width, height) = hints.fit(width, height, area, options.border);
            let max_x = area.width - width;
            let max_y = area.height - height;
            let (x, y) = f.position.unwrap_or((max_x / 2, max_y / 2));
            let corner = (
                i64::from(area.x) + i64::from(x.clamp(0, max_x)),
                i64::from(area.y) + i64::from(y.clamp(0, max_y)),
            );
            let size = (width, height);
            emit(Slot::at(f.id, area, corner, size, options.border, true));
        }
    }
}
