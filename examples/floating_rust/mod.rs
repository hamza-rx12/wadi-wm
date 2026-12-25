//! A local Rust policy using only Wadi's public API. See docs/floating.md.
use std::collections::BTreeMap;
use wadi::{
    desktop::DragKind,
    layout::{Direction, Rect, Slot, WindowId},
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
}

pub fn definition() -> Result<Definition<Command>, String> {
    Definition::new(
        "floating_rust",
        1,
        vec![Field {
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
        ],
    )
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    snap: i32,
    border: i32,
}

impl Settings {
    pub fn new(input: &[(String, Value)], border: i32) -> Result<Self, String> {
        let fields = definition()?.schema().validate(input)?;
        let [(_, Value::Integer(distance))] = fields.as_slice() else {
            return Err("floating_rust.snap_distance missing".into());
        };
        if !(0..=256).contains(&border) {
            return Err("invalid host border".into());
        }
        Ok(Self {
            snap: *distance as i32,
            border,
        })
    }
}

#[derive(Clone, Default)]
pub struct Floating {
    positions: BTreeMap<WindowId, (i32, i32)>,
    order: Vec<WindowId>,
    drag: Option<(WindowId, i32, i32)>,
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
        self.positions.insert(id, (offset, offset));
        self.order.push(id);
    }

    pub fn dragging(&self, id: WindowId) -> bool {
        self.drag.is_some_and(|d| d.0 == id)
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
        let (width, height) = w.hints.fit(320, 200, area, settings.border);
        let (x, y) = self.positions[&w.id];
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
        let Some(pos) = self.positions.get_mut(&id) else {
            return false;
        };
        let next = (x.saturating_add(delta.0), y.saturating_add(delta.1));
        std::mem::replace(pos, next) != next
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
                self.positions.remove(&id);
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
            Event::Focus(id) => self.raise(live, id),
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
            Event::BeginDrag {
                sample,
                kind: DragKind::Move,
                ..
            } => {
                if !live.window(sample.id).is_some_and(|w| w.focusable)
                    || Some(sample.work_area()) != area
                {
                    return Ok(false);
                }
                let Some(rect) = sample.local_rect() else {
                    return Ok(false);
                };
                self.drag = Some((sample.id, rect.x, rect.y));
                self.raise(live, sample.id)
            }
            Event::Drag { id, delta } => self
                .drag
                .is_some_and(|(w, x, y)| w == id && self.move_to(id, x, y, delta)),
            Event::EndDrag(id) => {
                if self.dragging(id) {
                    self.drag = None;
                }
                false
            }
            Event::BeginDrag { .. } => false,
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
            let (x, y) = self.positions[id];
            state::put(out, id.0);
            state::put_signed(out, x.into());
            state::put_signed(out, y.into());
        }
        true
    }

    fn restore(&mut self, saved: &[u8], live: &Live, _: &Settings) -> Result<(), &'static str> {
        let mut from = state::Reader::new(saved);
        let mut read = || {
            let id = WindowId(from.number()?);
            let (x, y) = (from.signed()?, from.signed()?);
            Some((id, (x.try_into().ok()?, y.try_into().ok()?)))
        };
        for _ in live.windows() {
            let (id, position) = read().ok_or("invalid saved position")?;
            if live.window(id).is_none() || self.positions.insert(id, position).is_some() {
                return Err("saved position without a window");
            }
            self.order.push(id);
        }
        from.finished()
            .then_some(())
            .ok_or("saved position without a window")
    }
}
