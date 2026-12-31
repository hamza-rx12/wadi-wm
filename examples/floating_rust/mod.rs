//! A local Rust policy using only Wadi's public API. See docs/floating.md.
use std::collections::{BTreeMap, BTreeSet};
use wadi::{
    desktop::{DragKind, Edges, OutputAction, OutputId, resize_rect},
    layout::{Direction, Rect, Size, Slot, WindowId},
    wm::{
        self, Abilities, Change, Event, Live, Past, Policy, Proposal, Target, View, Window,
        Workspace,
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
    /// On the active output. Carrying takes the focused window along.
    Workspace {
        number: u32,
        carry: bool,
    },
    /// The next one with windows, around the end.
    CycleWorkspace {
        forward: bool,
    },
    NextOutput(OutputAction),
    ToggleMaximized,
    Minimize,
    /// Bring back the window that was minimized last.
    RestoreMinimized,
}

pub fn definition() -> Result<Definition<Command>, String> {
    let numbered = |name: &'static str, carry| {
        (1..=9).map(move |number| {
            (
                format!("{name}_{number}"),
                Command::Workspace { number, carry },
            )
        })
    };
    let mut actions: Vec<_> = [
        ("bring_to_front", Command::BringToFront),
        ("move_right", Command::MoveBy(32, 0)),
        ("move_left", Command::MoveBy(-32, 0)),
        ("move_up", Command::MoveBy(0, -32)),
        ("move_down", Command::MoveBy(0, 32)),
        ("widen", Command::ResizeBy(64, 0)),
        ("narrow", Command::ResizeBy(-64, 0)),
        ("grow", Command::ResizeBy(0, 64)),
        ("shrink", Command::ResizeBy(0, -64)),
        ("next_workspace", Command::CycleWorkspace { forward: true }),
        (
            "previous_workspace",
            Command::CycleWorkspace { forward: false },
        ),
        (
            "focus_next_output",
            Command::NextOutput(OutputAction::Focus),
        ),
        (
            "move_to_next_output",
            Command::NextOutput(OutputAction::MoveWindow),
        ),
        (
            "move_workspace_to_next_output",
            Command::NextOutput(OutputAction::MoveWorkspace),
        ),
        ("toggle_maximized", Command::ToggleMaximized),
        ("minimize", Command::Minimize),
        ("restore_minimized", Command::RestoreMinimized),
    ]
    .map(|(name, command)| (name.to_owned(), command))
    .into();
    actions.extend(numbered("workspace", false));
    actions.extend(numbered("move_to_workspace", true));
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
        actions,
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

/// Every workspace belongs to one output. Without outputs, the last one keeps
/// its windows until another takes over.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct Home {
    output: Option<OutputId>,
    number: u32,
}

#[derive(Clone)]
pub struct Floating {
    places: BTreeMap<WindowId, Place>,
    /// Of all windows, bottom first.
    order: Vec<WindowId>,
    /// The workspace that each output shows.
    shown: BTreeMap<Option<OutputId>, u32>,
    active: Option<OutputId>,
    drag: Option<Drag>,
}

impl Default for Floating {
    fn default() -> Self {
        Self {
            places: BTreeMap::new(),
            order: Vec::new(),
            shown: BTreeMap::from([(None, 1)]),
            active: None,
            drag: None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Place {
    home: Home,
    x: i32,
    y: i32,
    /// Outer size, once the user has resized the window.
    size: Option<(i32, i32)>,
    /// It fills the screen, and the rest is where it returns to.
    maximized: bool,
    /// Grows with every minimized window. Zero for one that is not.
    minimized: u16,
}

#[derive(Clone, Copy)]
struct Drag {
    id: WindowId,
    /// It ends when the window leaves, since the start belongs to this area.
    home: Home,
    start: Rect,
    /// Where the pointer holds it.
    grip: (i32, i32),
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

/// Whether a window can fill an area.
fn fits(w: &Window, area: Rect) -> bool {
    w.hints.fit(area.width, area.height, area, 0) == (area.width, area.height)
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
    /// A window opens beside its parent and is shown.
    fn open(&mut self, live: &Live, w: Window) {
        if let Some(parent) = w.parent.filter(|id| self.places.contains_key(id)) {
            let Home { output, number } = self.places[&parent].home;
            self.go(output, number);
            self.restore(live, parent);
        }
        let offset = (1 + (self.order.len() % 8) as i32) * 40;
        self.places.insert(
            w.id,
            Place {
                home: self.here(),
                x: offset,
                y: offset,
                size: None,
                maximized: false,
                minimized: 0,
            },
        );
        self.order.push(w.id);
    }

    fn here(&self) -> Home {
        Home {
            output: self.active,
            number: self.shown[&self.active],
        }
    }

    fn visible(&self, live: &Live, id: WindowId) -> bool {
        let place = self.places.get(&id);
        place.is_some_and(|p| self.shown[&p.home.output] == p.home.number)
            && self.minimized(live, id).is_none()
    }

    /// A window with all that it belongs to, itself first.
    fn family<'a>(&'a self, live: &'a Live, id: WindowId) -> impl Iterator<Item = WindowId> + 'a {
        let parent = |id: &WindowId| live.window(*id)?.parent;
        let known = |id: &WindowId| self.places.contains_key(id);
        std::iter::successors(Some(id), parent)
            .take_while(known)
            .take(self.places.len())
    }

    /// Why a window is away. Dialogs go and return with their window.
    fn minimized(&self, live: &Live, id: WindowId) -> Option<WindowId> {
        self.family(live, id)
            .filter(|id| self.places[id].minimized > 0)
            .last()
    }

    fn minimize(&mut self, live: &Live, id: WindowId) -> bool {
        if self.minimized(live, id).is_some() {
            return false;
        }
        let Some(root) = self.family(live, id).last() else {
            return false;
        };
        let last = self.places.values().map(|p| p.minimized).max();
        let next = last.unwrap_or(0).saturating_add(1);
        self.places
            .get_mut(&root)
            .map(|p| p.minimized = next)
            .is_some()
    }

    /// Bring a window back with its family, above all others. Returns the
    /// window, or the dialog of it there that was used last.
    fn restore(&mut self, live: &Live, id: WindowId) -> Option<WindowId> {
        let away = self.minimized(live, id)?;
        let up: Vec<_> = self.family(live, id).collect();
        for id in up {
            if let Some(place) = self.places.get_mut(&id) {
                place.minimized = 0;
            }
        }
        for id in self.order.clone() {
            let back = self.family(live, id).any(|w| w == away);
            if back && self.minimized(live, id).is_none() {
                self.raise(live, id);
            }
        }
        let home = self.places[&id].home;
        self.order.iter().rev().copied().find(|other| {
            self.places[other].home == home && self.family(live, *other).any(|w| w == id)
        })
    }

    fn maximize(&mut self, live: &Live, id: WindowId, on: bool) -> bool {
        let Some(place) = self.places.get(&id) else {
            return false;
        };
        let area = place.home.output.and_then(|o| live.output(o)?.usable);
        // A window that cannot fill the screen stays as it is.
        let small = area.zip(live.window(id)).is_some_and(|(a, w)| !fits(w, a));
        if place.maximized == on || on && small {
            return false;
        }
        // Where a drag started belongs to the other size.
        self.drag = self.drag.filter(|drag| drag.id != id);
        self.places.get_mut(&id).map(|p| p.maximized = on).is_some()
    }

    /// Whether a window is maximized, and fits. The app can set a limit later,
    /// and another screen can be larger. It has its normal place meanwhile.
    fn filling(&self, w: &Window, area: Rect) -> bool {
        self.places[&w.id].maximized && fits(w, area)
    }

    /// The numbers with windows, in order.
    fn occupied(&self, output: Option<OutputId>) -> BTreeSet<u32> {
        let homes = self.places.values().map(|p| p.home);
        let homes = homes.filter(|home| home.output == output);
        homes.map(|home| home.number).collect()
    }

    fn go(&mut self, output: Option<OutputId>, number: u32) -> bool {
        let shown = self.shown.insert(output, number) != Some(number);
        std::mem::replace(&mut self.active, output) != output || shown
    }

    /// Give the windows of a workspace a new home. A taken number becomes the
    /// lowest free one.
    fn rehome(&mut self, from: Home, output: Option<OutputId>) -> u32 {
        let taken = self.occupied(output);
        let number = if taken.contains(&from.number) {
            (1..).find(|n| !taken.contains(n)).unwrap_or(from.number)
        } else {
            from.number
        };
        for place in self.places.values_mut().filter(|p| p.home == from) {
            place.home = Home { output, number };
        }
        number
    }

    fn connect(&mut self, live: &Live, output: OutputId) {
        let output = Some(output);
        if live.outputs().iter().all(|o| Some(o.id) == output) {
            let last = self.active;
            let number = self.shown.remove(&last).unwrap_or(1);
            self.shown.insert(output, number);
            self.active = output;
            let homes = self.places.values_mut().map(|p| &mut p.home);
            homes
                .filter(|h| h.output == last)
                .for_each(|h| h.output = output);
        } else {
            self.shown.insert(output, 1);
        }
    }

    fn disconnect(&mut self, live: &Live, output: OutputId) {
        let gone = Some(output);
        let Some(last) = live.outputs().last() else {
            return;
        };
        let was_active = self.active == gone;
        if was_active {
            let next = live.outputs().iter().find(|o| o.id > output);
            self.active = Some(next.unwrap_or(last).id);
        }
        let shown = self.shown.remove(&gone).unwrap_or(1);
        let mut numbers = self.occupied(gone);
        // The one that was visible chooses its number first.
        if numbers.remove(&shown) {
            let home = Home {
                output: gone,
                number: shown,
            };
            let number = self.rehome(home, self.active);
            if was_active {
                self.shown.insert(self.active, number);
            }
        }
        for number in numbers {
            let home = Home {
                output: gone,
                number,
            };
            self.rehome(home, self.active);
        }
    }

    /// Every workspace that exists, those on a screen first.
    fn workspaces(&self, live: &Live) -> impl Iterator<Item = (OutputId, u32, bool)> {
        let outputs = live.outputs().iter().map(|o| o.id);
        let shown = |id| self.shown[&Some(id)];
        let hidden = outputs.clone().flat_map(move |id| {
            let numbers = self.occupied(Some(id)).into_iter();
            let others = numbers.filter(move |number| *number != shown(id));
            others.map(move |number| (id, number, false))
        });
        outputs.map(move |id| (id, shown(id), true)).chain(hidden)
    }

    pub fn dragging(&self, id: WindowId) -> bool {
        self.drag.is_some_and(|d| d.id == id)
    }
    pub fn focus(&self, live: &Live) -> Option<WindowId> {
        let here = self.here();
        self.order.iter().rev().copied().find(|id| {
            self.places[id].home == here
                && live.window(*id).is_some_and(|w| w.focusable)
                && self.minimized(live, *id).is_none()
        })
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

    /// Go to a window and raise it.
    fn choose(&mut self, live: &Live, id: WindowId) -> bool {
        if !live.window(id).is_some_and(|w| w.focusable) {
            return false;
        }
        let restored = self.restore(live, id);
        let id = restored.unwrap_or(id);
        let Home { output, number } = self.places[&id].home;
        self.go(output, number) | self.raise(live, id) | restored.is_some()
    }

    /// Move the focused window and follow it.
    fn carry(&mut self, live: &Live, output: Option<OutputId>, number: u32) -> bool {
        let Some(id) = self.focus(live) else {
            return false;
        };
        if let Some(place) = self.places.get_mut(&id) {
            place.home = Home { output, number };
        }
        self.choose(live, id)
    }

    fn cycle(&mut self, forward: bool) -> bool {
        let Home { output, number } = self.here();
        let mut others = self.occupied(output);
        others.remove(&number);
        let next = if forward {
            others.range(number..).next().or(others.first())
        } else {
            others.range(..number).next_back().or(others.last())
        };
        next.copied().is_some_and(|number| self.go(output, number))
    }

    fn next_output(&mut self, live: &Live, action: OutputAction) -> bool {
        let mut outputs = live.outputs().iter().map(|o| Some(o.id));
        let first = outputs.next();
        let after = outputs.find(|id| *id > self.active);
        let Some(next) = after.or(first).filter(|id| *id != self.active) else {
            return false;
        };
        let here = self.here();
        match action {
            OutputAction::Focus => self.go(next, self.shown[&next]),
            OutputAction::MoveWindow => self.carry(live, next, self.shown[&next]),
            OutputAction::MoveWorkspace => {
                if !self.occupied(here.output).contains(&here.number) {
                    return false;
                }
                let number = self.rehome(here, next);
                self.go(next, number)
            }
        }
    }

    /// Where a visible window can be.
    fn area(&self, live: &Live, id: WindowId) -> Option<Rect> {
        let output = self.places.get(&id)?.home.output?;
        live.output(output)?
            .usable
            .filter(|_| self.visible(live, id))
    }

    fn rect(&self, w: &Window, area: Rect, settings: &Settings) -> Rect {
        if self.filling(w, area) {
            return Rect { x: 0, y: 0, ..area };
        }
        let Place { x, y, size, .. } = self.places[&w.id];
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
            .filter(|w| w.focusable && self.places[&w.id].home == self.here())
            .filter(|w| self.minimized(view.live, w.id).is_none())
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

    /// Take a maximized window off the edges. It returns to its old size and
    /// stays below the pointer.
    fn pull(&mut self, w: &Window, area: Rect, settings: &Settings) {
        if let Some(place) = self.places.get_mut(&w.id) {
            place.maximized = false;
        }
        let rect = self.rect(w, area, settings);
        if let Some(drag) = &mut self.drag {
            let (x, y) = drag.grip;
            let share = i64::from(x) * i64::from(rect.width);
            let share = share.div_euclid(i64::from(area.width));
            drag.start.x += x - share as i32;
            drag.start.y += y - y.min(rect.height / 2);
        }
    }

    fn drag_to(
        &mut self,
        view: &View<'_, Settings>,
        area: Rect,
        Drag {
            id, start, edges, ..
        }: Drag,
        delta: (i32, i32),
        snap: i32,
    ) -> bool {
        let Some(w) = view.live.window(id) else {
            return false;
        };
        let Some(edges) = edges else {
            if self.filling(w, area) {
                let away = delta.0.unsigned_abs().max(delta.1.unsigned_abs());
                if away <= snap.unsigned_abs() {
                    return false;
                }
                self.pull(w, area, view.settings);
            }
            let start = self.drag.map_or(start, |drag| drag.start);
            return self.move_to(id, start.x, start.y, delta);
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
            maximized: false,
            ..self.places[&id]
        };
        self.places.insert(id, place) != Some(place)
    }
}

impl Policy for Floating {
    type Command = Command;
    type Placement = ();
    type Settings = Settings;

    fn abilities(&self) -> Abilities {
        Abilities {
            maximize: true,
            minimize: true,
        }
    }

    fn initialize(&mut self, live: &Live, past: &Past, _: &Settings) -> Result<(), &'static str> {
        for o in live.outputs() {
            let number = past.shown_on(o.id).unwrap_or(1);
            self.shown.insert(Some(o.id), number);
        }
        let usable = live.outputs().iter().find(|o| o.usable.is_some());
        let first = usable.or(live.outputs().first()).map(|o| o.id);
        if let Some(id) = past.active().or(first) {
            self.shown.remove(&None);
            self.active = Some(id);
        }
        let (here, shown) = (self.here(), self.shown.clone());
        for w in live.windows() {
            self.open(live, *w);
            if let (Some(home), Some(place)) = (past.home(w.id), self.places.get_mut(&w.id)) {
                place.home = Home {
                    output: Some(home.output),
                    number: home.number,
                };
            }
            // It may have gone to the parent.
            self.go(here.output, here.number);
        }
        self.shown = shown;
        Ok(())
    }

    fn homes(&self) -> Vec<wm::Home> {
        let homes = self.places.iter().filter_map(|(&window, place)| {
            Some(wm::Home {
                window,
                output: place.home.output?,
                number: place.home.number,
            })
        });
        homes.collect()
    }

    fn update(
        &mut self,
        view: View<'_, Settings>,
        event: Event<Command>,
    ) -> Result<bool, &'static str> {
        let live = view.live;
        let focused = |wm: &Self| {
            let w = live.window(wm.focus(live)?)?;
            Some((*w, wm.area(live, w.id)?))
        };
        let changed = match event {
            Event::Change(Change::Open(w)) | Event::OpenWith(w, ()) => {
                self.open(live, w);
                true
            }
            Event::Change(Change::Close(id)) => {
                self.places.remove(&id);
                self.order.retain(|&w| w != id);
                true
            }
            Event::Change(Change::Update(_)) => true,
            Event::Change(change) => {
                match change {
                    Change::Connect(o) => self.connect(live, o.id),
                    Change::Disconnect(id) => self.disconnect(live, id),
                    _ => {}
                }
                self.drag = None;
                true
            }
            Event::Focus(id) => self.visible(live, id) && self.choose(live, id),
            Event::Reveal(id) => self.choose(live, id),
            Event::Maximize(id, on) => self.maximize(live, id, on),
            Event::Minimize(id) => self.minimize(live, id),
            Event::Workspace(output, number) => {
                let output = Some(output);
                let exists =
                    self.shown[&output] == number || self.occupied(output).contains(&number);
                exists && self.go(output, number)
            }
            Event::Navigate(dir) => focused(self)
                .and_then(|(_, area)| self.neighbor(&view, area, dir))
                .is_some_and(|id| self.raise(live, id)),
            Event::Command(command) => match command {
                Command::BringToFront => self.focus(live).is_some_and(|id| self.raise(live, id)),
                Command::Workspace { number, .. } if number == self.here().number => false,
                Command::Workspace {
                    number,
                    carry: true,
                } => self.carry(live, self.active, number),
                Command::Workspace { number, .. } => self.go(self.active, number),
                Command::CycleWorkspace { forward } => self.cycle(forward),
                Command::NextOutput(action) => self.next_output(live, action),
                Command::ToggleMaximized => self.focus(live).is_some_and(|id| {
                    let on = !self.places[&id].maximized;
                    self.maximize(live, id, on)
                }),
                Command::Minimize => self.focus(live).is_some_and(|id| self.minimize(live, id)),
                Command::RestoreMinimized => {
                    let away = self.places.iter().filter(|(_, p)| p.minimized > 0);
                    let last = away.max_by_key(|(_, p)| p.minimized);
                    last.map(|(&id, _)| id)
                        .is_some_and(|id| self.choose(live, id))
                }
                Command::MoveBy(dx, dy) => {
                    let Some((w, area)) = focused(self) else {
                        return Ok(false);
                    };
                    let rect = self.rect(&w, area, view.settings);
                    !self.filling(&w, area) && self.move_to(w.id, rect.x, rect.y, (dx, dy))
                }
                Command::ResizeBy(dx, dy) => {
                    let Some((w, area)) = focused(self) else {
                        return Ok(false);
                    };
                    let corner = Drag {
                        id: w.id,
                        home: self.here(),
                        start: self.rect(&w, area, view.settings),
                        grip: (0, 0),
                        edges: Some(Edges {
                            right: dx != 0,
                            bottom: dy != 0,
                            ..Edges::default()
                        }),
                    };
                    self.drag_to(&view, area, corner, (dx, dy), 0)
                }
            },
            Event::BeginDrag {
                sample, kind, grip, ..
            } => {
                if !live.window(sample.id).is_some_and(|w| w.focusable)
                    || self.area(live, sample.id) != Some(sample.work_area())
                {
                    return Ok(false);
                }
                let Some(start) = sample.local_rect() else {
                    return Ok(false);
                };
                self.drag = Some(Drag {
                    id: sample.id,
                    home: self.places[&sample.id].home,
                    start,
                    grip,
                    edges: match kind {
                        DragKind::Move => None,
                        DragKind::Resize(edges) => Some(edges),
                    },
                });
                self.choose(live, sample.id)
            }
            Event::Drag { id, delta } => {
                let drag = self.drag.filter(|drag| drag.id == id);
                drag.zip(self.area(live, id)).is_some_and(|(drag, area)| {
                    self.drag_to(&view, area, drag, delta, view.settings.snap)
                })
            }
            Event::EndDrag(id) => {
                if self.dragging(id) {
                    self.drag = None;
                }
                false
            }
        };
        self.drag = self.drag.filter(|drag| {
            let place = self.places.get(&drag.id);
            place.is_some_and(|p| p.home == drag.home) && self.visible(live, drag.id)
        });
        Ok(changed)
    }

    fn propose(
        &mut self,
        view: View<'_, Settings>,
        out: &mut Proposal,
    ) -> Result<(), &'static str> {
        out.restack(&self.order);
        out.hide_rest = true;
        let live = view.live;
        for (output, number, shown) in self.workspaces(live).take(Workspace::LIMIT) {
            out.workspace(Workspace {
                output,
                number,
                name: String::new(),
                shown,
            });
        }
        out.active = self.active.filter(|&id| live.output(id).is_some());
        let usable = out.active.and_then(|id| live.output(id)?.usable);
        out.focus = usable.and_then(|_| self.focus(live));
        for w in live.windows() {
            if self.minimized(live, w.id).is_some() {
                out.target(Target::Minimized(w.id));
                continue;
            }
            let Some(area) = self.area(live, w.id) else {
                continue;
            };
            let Some(output) = self.places[&w.id].home.output else {
                continue;
            };
            let mut r = self.rect(w, area, view.settings);
            r.x += area.x;
            r.y += area.y;
            let maximized = self.filling(w, area);
            let border = if maximized { 0 } else { view.settings.border };
            let border = border.min((r.width.min(r.height) - 1) / 2);
            let mut slot =
                Slot::new(w.id, area, r, border, true).ok_or("invalid floating placement")?;
            slot.maximized = maximized;
            out.target(Target::Placed(output, slot));
        }
        Ok(())
    }

    fn save(&self, out: &mut Vec<u8>) -> bool {
        let put_output = |out: &mut Vec<u8>, id: Option<OutputId>| {
            state::put(out, id.is_some().into());
            state::put(out, id.map_or(0, |id| id.0));
        };
        put_output(out, self.active);
        state::put(out, self.shown.len() as u64);
        for (&output, &number) in &self.shown {
            put_output(out, output);
            state::put(out, number.into());
        }
        for id in &self.order {
            let place = self.places[id];
            let Place { home, x, y, .. } = place;
            let (width, height) = place.size.unwrap_or_default();
            state::put(out, id.0);
            put_output(out, home.output);
            state::put(out, home.number.into());
            for n in [x, y, width, height] {
                state::put_signed(out, n.into());
            }
            state::put(out, place.maximized.into());
            state::put(out, place.minimized.into());
        }
        true
    }

    fn restore(&mut self, saved: &[u8], live: &Live, _: &Settings) -> Result<(), &'static str> {
        self.read(state::Reader::new(saved), live)
            .ok_or("invalid saved windows")
    }
}

impl Floating {
    /// Accept only state that holds exactly these windows and outputs.
    fn read(&mut self, mut from: state::Reader, live: &Live) -> Option<()> {
        let output = |from: &mut state::Reader| {
            let known = from.flag()?;
            let id = OutputId(from.number()?);
            Some(known.then_some(id))
        };
        let number = |from: &mut state::Reader| {
            let number = u32::try_from(from.number()?).ok()?;
            (number > 0).then_some(number)
        };
        self.active = output(&mut from)?;
        self.shown.clear();
        for _ in 0..from.count()? {
            let id = output(&mut from)?;
            self.shown.insert(id, number(&mut from)?);
        }
        for _ in live.windows() {
            let id = WindowId(from.number()?);
            let home = Home {
                output: output(&mut from)?,
                number: number(&mut from)?,
            };
            let mut next = || i32::try_from(from.signed()?).ok();
            let (x, y, width, height) = (next()?, next()?, next()?, next()?);
            let size = match (width, height) {
                (0, 0) => None,
                (1.., 1..) => Some((width, height)),
                _ => return None,
            };
            live.window(id)?;
            self.shown.get(&home.output)?;
            let place = Place {
                home,
                x,
                y,
                size,
                maximized: from.flag()?,
                minimized: from.number()?.try_into().ok()?,
            };
            if self.places.insert(id, place).is_some() {
                return None;
            }
            self.order.push(id);
        }
        // Without outputs, the last one is still here.
        let outputs = live.outputs().iter().map(|o| Some(o.id));
        let same = self.shown.keys().copied().eq(outputs)
            || live.outputs().is_empty() && self.shown.len() == 1;
        (same && self.shown.contains_key(&self.active) && from.finished()).then_some(())
    }
}
