//! A window manager without workspaces, columns or layers. Windows lie on an
//! endless plane, and the displays are one view that moves over it.
//!
//! It is a test, not a product: it uses the engine and nothing else, so it shows
//! what the engine expects of a WM that has none of our ideas.
use std::collections::BTreeMap;
use wadi_engine::{
    Change, Decision, Direction, DragKind, Event, Live, Now, Output, OutputId, Past, Rect, Slot,
    Target, Window, WindowId, Wm, state,
};

/// How far one key moves the view.
pub const STEP: i64 = 200;
/// From the corner of the view to a new window. The next ones lie further in.
pub const CORNER: i64 = 40;
/// Outer size of a window whose app has chosen none.
pub const SIZE: (i32, i32) = (640, 400);
/// No window is larger. The size of a display does not matter here.
const LARGEST: Rect = Rect {
    x: 0,
    y: 0,
    width: 1 << 14,
    height: 1 << 14,
};

/// On the plane, or relative to the view.
type Point = (i64, i64);

fn add(a: Point, b: Point) -> Point {
    (a.0.saturating_add(b.0), a.1.saturating_add(b.1))
}

fn sub(a: Point, b: Point) -> Point {
    (a.0.saturating_sub(b.0), a.1.saturating_sub(b.1))
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Settings {
    pub border: i32,
    /// Fail when the view should move up, to test what happens then.
    pub trap: bool,
}

#[derive(Clone, Default)]
pub struct Canvas {
    /// The outer corner of each window on the plane.
    places: BTreeMap<WindowId, Point>,
    /// What lies at the global origin of the displays.
    view: Point,
    /// The chosen window. It has the focus only while it is in sight.
    chosen: Option<WindowId>,
    /// The window under the mouse, and its corner in the view at the press.
    held: Option<(WindowId, Point)>,
}

impl Canvas {
    pub fn dragging(&self, id: WindowId) -> bool {
        self.held.is_some_and(|(held, _)| held == id)
    }

    /// The engine refuses a focus that nobody can see.
    pub fn focus(&self, live: &Live, settings: &Settings) -> Option<WindowId> {
        let in_sight = |id: &WindowId| self.sight(live, *id, settings).is_some();
        self.chosen.filter(in_sight)
    }

    /// The display where a window could have the focus.
    fn sight(&self, live: &Live, id: WindowId, settings: &Settings) -> Option<OutputId> {
        let w = live.window(id).filter(|w| w.focusable)?;
        let (output, slot) = self.place(live, w, settings)?;
        shown(slot).map(|_| output)
    }

    /// A window belongs to the display that shows most of it. Out of sight, any
    /// display will do.
    fn place(&self, live: &Live, w: &Window, settings: &Settings) -> Option<(OutputId, Slot)> {
        let at = sub(*self.places.get(&w.id)?, self.view);
        let size = w.hints.preferred(settings.border).unwrap_or(SIZE);
        let size = w.hints.fit(size.0, size.1, LARGEST, settings.border);
        let slot = |o: &Output| {
            let slot = Slot::at(w.id, o.usable?, at, size, settings.border, true);
            Some((o.id, slot))
        };
        let slots = live.outputs().iter().filter_map(slot);
        slots.max_by_key(|(_, slot)| shown(*slot))
    }

    /// The display in use, and its corner on the plane. Without one, the view
    /// is still there.
    fn here(&self, live: &Live, settings: &Settings) -> (Option<OutputId>, Point) {
        let focused = self.chosen.and_then(|id| self.sight(live, id, settings));
        let output = focused
            .and_then(|id| live.output(id))
            .or(live.outputs().iter().find(|o| o.usable.is_some()));
        let corner = output
            .and_then(|o| o.usable)
            .map_or((0, 0), |area| (i64::from(area.x), i64::from(area.y)));
        (output.map(|o| o.id), add(self.view, corner))
    }

    fn open(&mut self, live: &Live, w: Window, settings: &Settings) {
        let (_, corner) = self.here(live, settings);
        let inside = CORNER * (1 + self.places.len() as i64 % 8);
        self.places.insert(w.id, add(corner, (inside, inside)));
        if w.focusable {
            self.chosen = Some(w.id);
        }
    }

    /// Choose a window, and move the view if it is out of sight.
    fn reveal(&mut self, live: &Live, w: &Window, settings: &Settings) {
        let slot = self.place(live, w, settings);
        if slot.and_then(|(_, slot)| shown(slot)).is_none() {
            let (_, corner) = self.here(live, settings);
            let from = add(corner, (CORNER, CORNER));
            self.view = add(self.view, sub(self.places[&w.id], from));
        }
        if w.focusable {
            self.chosen = Some(w.id);
        }
    }

    /// A held window stays under the pointer, so it comes along.
    fn go(&mut self, by: Point) {
        self.view = add(self.view, by);
        if let Some((id, _)) = self.held
            && let Some(place) = self.places.get_mut(&id)
        {
            *place = add(*place, by);
        }
    }
}

/// How many pixels of a window are in sight. None if there are none.
fn shown(slot: Slot) -> Option<i64> {
    let clip = slot.frame((slot.width, slot.height))?.clip;
    Some(i64::from(clip.width) * i64::from(clip.height))
}

impl Wm for Canvas {
    type Command = ();
    type Placement = ();
    type Settings = Settings;

    fn initialize(
        &mut self,
        live: &Live,
        _: &Past,
        settings: &Settings,
    ) -> Result<(), &'static str> {
        for &w in live.windows() {
            self.open(live, w, settings);
        }
        Ok(())
    }

    fn update(&mut self, now: Now<'_, Settings>, event: Event<()>) -> Result<bool, &'static str> {
        let (live, settings) = (now.live, now.settings);
        let known = |id| live.window(id).filter(|w| w.focusable);
        let changed = match event {
            Event::OpenWith(w, ()) | Event::Change(Change::Open(w)) => {
                self.open(live, w, settings);
                true
            }
            Event::Change(Change::Close(id)) => {
                self.places.remove(&id);
                if self.chosen == Some(id) {
                    // The highest window that is still in sight.
                    let mut rest = now.previous.stack().iter().rev();
                    let next = rest.find(|id| self.sight(live, **id, settings).is_some());
                    self.chosen = next.copied();
                }
                true
            }
            // Places do not depend on displays. Sizes and the focus follow.
            Event::Change(_) => true,
            Event::Focus(id) => {
                let chosen = known(id).map(|w| w.id);
                chosen.is_some() && std::mem::replace(&mut self.chosen, chosen) != chosen
            }
            Event::Reveal(id) => {
                if let Some(w) = live.window(id) {
                    self.reveal(live, w, settings);
                }
                true
            }
            Event::Navigate(Direction::Up) if settings.trap => {
                return Err("the canvas fell into its trap");
            }
            Event::Navigate(dir) => {
                self.go(match dir {
                    Direction::Left => (-STEP, 0),
                    Direction::Right => (STEP, 0),
                    Direction::Up => (0, -STEP),
                    Direction::Down => (0, STEP),
                });
                true
            }
            // Begin where the window is drawn. It can still be on its way.
            Event::BeginDrag {
                sample,
                kind: DragKind::Move,
                ..
            } if known(sample.id).is_some() => {
                let border = i64::from(sample.border);
                self.held = Some((sample.id, sub(sample.origin(), (border, border))));
                self.chosen = Some(sample.id);
                true
            }
            Event::Drag { id, delta } => match self.held {
                Some((held, start)) if held == id => {
                    let moved = add(start, (delta.0.into(), delta.1.into()));
                    let place = add(self.view, moved);
                    self.places.insert(id, place) != Some(place)
                }
                _ => false,
            },
            Event::EndDrag(id) => {
                self.held = self.held.filter(|(held, _)| *held != id);
                false
            }
            // It has no groups, and none of the other abilities.
            _ => false,
        };
        let focus = self.focus(live, settings);
        self.held = self.held.filter(|(id, _)| Some(*id) == focus);
        Ok(changed)
    }

    fn decide(&mut self, now: Now<'_, Settings>, out: &mut Decision) -> Result<(), &'static str> {
        let (live, settings) = (now.live, now.settings);
        out.hide_rest = true;
        out.raise_focus = true;
        out.active = self.here(live, settings).0;
        out.focus = self.focus(live, settings);
        for w in live.windows() {
            if let Some((output, slot)) = self.place(live, w, settings) {
                out.target(Target::Placed(output, slot));
            }
        }
        Ok(())
    }

    fn save(&self, out: &mut Vec<u8>) -> bool {
        state::put(out, self.chosen.is_some().into());
        state::put(out, self.chosen.map_or(0, |id| id.0));
        for n in [self.view.0, self.view.1] {
            state::put_signed(out, n);
        }
        for (id, place) in &self.places {
            state::put(out, id.0);
            state::put_signed(out, place.0);
            state::put_signed(out, place.1);
        }
        true
    }

    fn restore(&mut self, saved: &[u8], live: &Live, _: &Settings) -> Result<(), &'static str> {
        self.read(state::Reader::new(saved), live)
            .ok_or("invalid saved canvas")
    }
}

impl Canvas {
    /// Accept only state that holds exactly these windows.
    fn read(&mut self, mut from: state::Reader, live: &Live) -> Option<()> {
        let chosen = from.flag()?;
        let id = WindowId(from.number()?);
        self.chosen = chosen.then_some(id);
        self.view = (from.signed()?, from.signed()?);
        for w in live.windows() {
            if from.number()? != w.id.0 {
                return None;
            }
            self.places.insert(w.id, (from.signed()?, from.signed()?));
        }
        let known = self.chosen.is_none_or(|id| live.window(id).is_some());
        (known && from.finished()).then_some(())
    }
}
