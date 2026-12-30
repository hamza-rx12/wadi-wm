//! A local Rust policy using only Wadi's public API. See docs/floating.md.
use std::collections::BTreeMap;
use wadi::{
    desktop::{DragKind, Edges, resize_rect},
    layout::{Direction, Rect, Size, Slot, WindowId},
    wm::{
        Change, Event, Live, Policy, Proposal, Target, View, Window,
        descriptor::{Definition, Field, Kind, Value},
        state,
    },
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Command {
    BringToFront,
    MoveBy(i32, i32),
    /// Move the right and bottom edges.
    ResizeBy(i32, i32),
}

pub fn definition() -> Result<Definition<Command>, String> {
    Definition::new(
        "floating_rust",
        1,
        vec![
        Field {
            name: "natural_size".into(),
            description: "Open a window in the size that the app chooses.".into(),
            kind: Kind::Boolean,
            default: Value::Boolean(true),
        },
        size("default_width", "Width of any other new window: a share of the screen, or pixels.", 600),
        size("default_height", "Height of any other new window: a share of the screen, or pixels.", 700),
        Field {
            name: "snap_distance".into(),
            description:
                "Distance in logical pixels for snapping to a usable edge. Zero disables snapping."
                    .into(),
            kind: Kind::Integer { min: 0, max: 4096 },
            default: Value::Integer(12),
        }],
        vec![
            ("bring_to_front".into(), Command::BringToFront),
            ("move_right".into(), Command::MoveBy(32, 0)),
            ("move_left".into(), Command::MoveBy(-32, 0)),
            ("move_up".into(), Command::MoveBy(0, -32)),
            ("move_down".into(), Command::MoveBy(0, 32)),
            ("widen".into(), Command::ResizeBy(64, 0)),
            ("narrow".into(), Command::ResizeBy(-64, 0)),
            ("grow".into(), Command::ResizeBy(0, 64)),
            ("shrink".into(), Command::ResizeBy(0, -64)),
        ],
    )
}

fn size(name: &str, description: &str, share: u16) -> Field {
    Field {
        name: name.into(),
        description: description.into(),
        kind: Kind::Size,
        default: Value::Size(Size::Ratio(share)),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    natural: bool,
    size: (Size, Size),
    snap: i32,
    border: i32,
}

impl Settings {
    pub fn new(input: &[(String, Value)], border: i32) -> Result<Self, String> {
        let fields = definition()?.schema().validate(input)?;
        let [
            (_, Value::Boolean(natural)),
            (_, Value::Size(width)),
            (_, Value::Size(height)),
            (_, Value::Integer(distance)),
        ] = fields.as_slice()
        else {
            return Err("floating_rust settings missing".into());
        };
        if !(0..=256).contains(&border) {
            return Err("invalid host border".into());
        }
        Ok(Self {
            natural: *natural,
            size: (*width, *height),
            snap: *distance as i32,
            border,
        })
    }
}

#[derive(Clone, Default)]
pub struct Floating {
    places: BTreeMap<WindowId, Place>,
    order: Vec<WindowId>,
    drag: Option<Drag>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Place {
    x: i32,
    y: i32,
    /// Outer size, once the user has resized the window.
    size: Option<(i32, i32)>,
}

#[derive(Clone, Copy)]
struct Drag {
    id: WindowId,
    start: Rect,
    /// None moves the window.
    edges: Option<Edges>,
}

fn share(size: Size, available: i32) -> i32 {
    match size {
        Size::Pixels(n) => n,
        Size::Ratio(n) => (i64::from(available) * i64::from(n) / 1000) as i32,
    }
}

/// Stop a dragged edge at the border of the screen once it comes close.
fn stop(delta: i32, start: i32, length: i32, limit: i32, leading: bool, distance: i32) -> i32 {
    let gap = if leading {
        start
    } else {
        limit - start - length
    };
    let left = i64::from(gap) + i64::from(delta) * if leading { 1 } else { -1 };
    if left > i64::from(distance) {
        delta
    } else if leading {
        -gap
    } else {
        gap
    }
}

fn snap(value: i32, limit: i32, distance: i32) -> i32 {
    let pos = value.clamp(0, limit);
    if pos.min(limit - pos) > distance {
        pos
    } else if pos <= limit - pos {
        0
    } else {
        limit
    }
}

impl Floating {
    fn open(&mut self, id: WindowId) {
        let offset = (1 + (self.order.len() % 8) as i32) * 40;
        self.places.insert(
            id,
            Place {
                x: offset,
                y: offset,
                size: None,
            },
        );
        self.order.push(id);
    }

    pub fn dragging(&self, id: WindowId) -> bool {
        self.drag.is_some_and(|d| d.id == id)
    }
    pub fn focus(&self, live: &Live) -> Option<WindowId> {
        self.order
            .iter()
            .rev()
            .copied()
            .find(|&id| live.window(id).is_some_and(|w| w.focusable))
    }

    fn raise(&mut self, live: &Live, id: WindowId) -> bool {
        if self.order.last() == Some(&id) || !live.window(id).is_some_and(|w| w.focusable) {
            return false;
        }
        let Some(i) = self.order.iter().position(|&w| w == id) else {
            return false;
        };
        self.order[i..].rotate_left(1);
        true
    }

    fn rect(&self, w: &Window, area: Rect, settings: &Settings) -> Rect {
        let Place { x, y, size } = self.places[&w.id];
        let own = || {
            let own = w.hints.preferred(settings.border);
            own.filter(|_| settings.natural)
        };
        let (width, height) = size.or_else(own).unwrap_or_else(|| {
            let (width, height) = settings.size;
            (share(width, area.width), share(height, area.height))
        });
        let (width, height) = w.hints.fit(width, height, area, settings.border);
        Rect {
            x: snap(x, area.width - width, settings.snap),
            y: snap(y, area.height - height, settings.snap),
            width,
            height,
        }
    }

    fn neighbor(&self, view: &View<'_, Settings>, area: Rect, dir: Direction) -> Option<WindowId> {
        let center = |w: &Window| {
            let r = self.rect(w, area, view.settings);
            (
                2 * i128::from(r.x) + i128::from(r.width),
                2 * i128::from(r.y) + i128::from(r.height),
            )
        };
        let (x, y) = center(view.live.window(self.focus(view.live)?)?);
        view.live
            .windows()
            .iter()
            .filter(|w| w.focusable)
            .filter_map(|w| {
                let (a, b) = center(w);
                let (dx, dy) = (a - x, b - y);
                let eligible = match dir {
                    Direction::Left => dx < 0,
                    Direction::Right => dx > 0,
                    Direction::Up => dy < 0,
                    Direction::Down => dy > 0,
                };
                eligible.then_some((dx * dx + dy * dy, w.id))
            })
            .min()
            .map(|(_, id)| id)
    }

    fn move_to(&mut self, id: WindowId, x: i32, y: i32, delta: (i32, i32)) -> bool {
        let Some(place) = self.places.get_mut(&id) else {
            return false;
        };
        let next = Place {
            x: x.saturating_add(delta.0),
            y: y.saturating_add(delta.1),
            ..*place
        };
        std::mem::replace(place, next) != next
    }

    fn drag_to(
        &mut self,
        view: &View<'_, Settings>,
        area: Rect,
        Drag { id, start, edges }: Drag,
        delta: (i32, i32),
        snap: i32,
    ) -> bool {
        let Some(edges) = edges else {
            return self.move_to(id, start.x, start.y, delta);
        };
        let Some(w) = view.live.window(id) else {
            return false;
        };
        let border = view.settings.border;
        let dx = stop(delta.0, start.x, start.width, area.width, edges.left, snap);
        let dy = stop(delta.1, start.y, start.height, area.height, edges.top, snap);
        let next = resize_rect(start, edges, dx, dy, Some((area, w.hints, border)));
        // A press without a real change must not fix a size.
        if next == self.rect(w, area, view.settings) {
            return false;
        }
        let place = Place {
            x: next.x,
            y: next.y,
            size: Some((next.width, next.height)),
        };
        self.places.insert(id, place) != Some(place)
    }
}

impl Policy for Floating {
    type Command = Command;
    type Placement = ();
    type Settings = Settings;

    fn initialize(&mut self, live: &Live, _: &Settings) -> Result<(), &'static str> {
        for w in live.windows() {
            self.open(w.id);
        }
        Ok(())
    }

    fn update(
        &mut self,
        view: View<'_, Settings>,
        event: Event<Command>,
    ) -> Result<bool, &'static str> {
        let live = view.live;
        let area = live.outputs().iter().find_map(|o| o.usable);
        Ok(match event {
            Event::Change(Change::Open(w)) | Event::OpenWith(w, ()) => {
                self.open(w.id);
                true
            }
            Event::Change(Change::Close(id)) => {
                self.places.remove(&id);
                self.order.retain(|&w| w != id);
                if self.dragging(id) {
                    self.drag = None;
                }
                true
            }
            Event::Change(Change::Update(_)) => true,
            Event::Change(_) => {
                self.drag = None;
                true
            }
            Event::Focus(id) | Event::Reveal(id) => self.raise(live, id),
            Event::Workspace(..) => false,
            Event::Navigate(dir) => area
                .and_then(|a| self.neighbor(&view, a, dir))
                .is_some_and(|id| self.raise(live, id)),
            Event::Command(Command::BringToFront) => {
                self.focus(live).is_some_and(|id| self.raise(live, id))
            }
            Event::Command(Command::MoveBy(dx, dy)) => {
                let Some((w, area)) = self.focus(live).and_then(|id| live.window(id)).zip(area)
                else {
                    return Ok(false);
                };
                let rect = self.rect(w, area, view.settings);
                self.move_to(w.id, rect.x, rect.y, (dx, dy))
            }
            Event::Command(Command::ResizeBy(dx, dy)) => {
                let Some((w, area)) = self.focus(live).and_then(|id| live.window(id)).zip(area)
                else {
                    return Ok(false);
                };
                let corner = Drag {
                    id: w.id,
                    start: self.rect(w, area, view.settings),
                    edges: Some(Edges {
                        right: dx != 0,
                        bottom: dy != 0,
                        ..Edges::default()
                    }),
                };
                self.drag_to(&view, area, corner, (dx, dy), 0)
            }
            Event::BeginDrag { sample, kind, .. } => {
                if !live.window(sample.id).is_some_and(|w| w.focusable)
                    || Some(sample.work_area()) != area
                {
                    return Ok(false);
                }
                let Some(start) = sample.local_rect() else {
                    return Ok(false);
                };
                self.drag = Some(Drag {
                    id: sample.id,
                    start,
                    edges: match kind {
                        DragKind::Move => None,
                        DragKind::Resize(edges) => Some(edges),
                    },
                });
                self.raise(live, sample.id)
            }
            Event::Drag { id, delta } => {
                let drag = self.drag.filter(|drag| drag.id == id);
                drag.zip(area).is_some_and(|(drag, area)| {
                    self.drag_to(&view, area, drag, delta, view.settings.snap)
                })
            }
            Event::EndDrag(id) => {
                if self.dragging(id) {
                    self.drag = None;
                }
                false
            }
        })
    }

    fn propose(
        &mut self,
        view: View<'_, Settings>,
        out: &mut Proposal,
    ) -> Result<(), &'static str> {
        out.restack(&self.order);
        out.hide_rest = true;
        let Some((output, area)) = view
            .live
            .outputs()
            .iter()
            .find_map(|o| Some((o.id, o.usable?)))
        else {
            return Ok(());
        };
        out.active = Some(output);
        out.focus = self.focus(view.live);
        for w in view.live.windows() {
            let mut r = self.rect(w, area, view.settings);
            r.x += area.x;
            r.y += area.y;
            let border = view.settings.border.min((r.width.min(r.height) - 1) / 2);
            let slot =
                Slot::new(w.id, area, r, border, true).ok_or("invalid floating placement")?;
            out.target(Target::Placed(output, slot));
        }
        Ok(())
    }

    fn save(&self, out: &mut Vec<u8>) -> bool {
        for id in &self.order {
            let Place { x, y, size } = self.places[id];
            let (width, height) = size.unwrap_or_default();
            state::put(out, id.0);
            for n in [x, y, width, height] {
                state::put_signed(out, n.into());
            }
        }
        true
    }

    fn restore(&mut self, saved: &[u8], live: &Live, _: &Settings) -> Result<(), &'static str> {
        let mut from = state::Reader::new(saved);
        let mut read = || {
            let id = WindowId(from.number()?);
            let mut next = || i32::try_from(from.signed()?).ok();
            let (x, y, width, height) = (next()?, next()?, next()?, next()?);
            let size = match (width, height) {
                (0, 0) => None,
                (1.., 1..) => Some((width, height)),
                _ => return None,
            };
            Some((id, Place { x, y, size }))
        };
        for _ in live.windows() {
            let (id, place) = read().ok_or("invalid saved position")?;
            if live.window(id).is_none() || self.places.insert(id, place).is_some() {
                return Err("saved position without a window");
            }
            self.order.push(id);
        }
        from.finished()
            .then_some(())
            .ok_or("saved position without a window")
    }
}
