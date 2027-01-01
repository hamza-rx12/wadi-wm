//! The canvas without a display. This crate has no dependency, so the compiler
//! proves that it needs nothing of ours but the engine.
mod canvas;
use canvas::{CORNER, Canvas, SIZE, STEP, Settings};
use wadi_engine::{
    Accepted, Change, Decision, Direction, DragKind, Edges, Engine, Error, Event, Invalid,
    Inventory, Live, Now, Output, OutputId, Past, Rect, SizeHints, Slot, Target, Window, WindowId,
    Wm,
};

const AREA: Rect = Rect {
    x: 100,
    y: 50,
    width: 1000,
    height: 700,
};
const SETTINGS: Settings = Settings {
    border: 3,
    trap: false,
};

fn display(id: u64, area: Rect) -> Event<()> {
    Event::Change(Change::Connect(Output {
        id: OutputId(id),
        area,
        usable: Some(area),
    }))
}

fn open(id: u64) -> Event<()> {
    Event::Change(Change::Open(Window::new(WindowId(id))))
}

fn close(id: u64) -> Event<()> {
    Event::Change(Change::Close(WindowId(id)))
}

/// One display and two windows.
fn pair() -> Engine<Canvas> {
    let mut engine = Engine::new(Canvas::default(), SETTINGS);
    engine
        .dispatch([display(1, AREA), open(1), open(2)])
        .unwrap();
    engine
}

fn slot(accepted: &Accepted, id: u64) -> Option<Slot> {
    match accepted.target(WindowId(id)) {
        Some(Target::Placed(_, slot)) => Some(slot),
        _ => None,
    }
}

/// The outer corner, relative to the usable area.
fn corner(engine: &Engine<Canvas>, id: u64) -> (i64, i64) {
    let slot = slot(engine.accepted(), id).unwrap();
    let (x, y) = slot.origin();
    let area = slot.work_area();
    let border = i64::from(slot.border);
    (
        x - border - i64::from(area.x),
        y - border - i64::from(area.y),
    )
}

fn grab(engine: &Engine<Canvas>, id: u64, kind: DragKind) -> Event<()> {
    Event::BeginDrag {
        sample: slot(engine.accepted(), id).unwrap(),
        moving: false,
        kind,
        grip: (5, 5),
    }
}

/// What a host sends to a new process.
fn copy(live: &Live, decision: &Accepted) -> Inventory {
    let mut inventory = Inventory::default();
    for &o in live.outputs() {
        inventory.apply(Change::Connect(o)).unwrap();
    }
    for &w in live.windows() {
        inventory.apply(Change::Open(w)).unwrap();
    }
    inventory
        .publish(
            decision.targets(),
            Some(decision.stack()),
            decision.active(),
            decision.focus(),
            decision.grab().is_some(),
            decision.groups(),
        )
        .unwrap();
    inventory
}

/// The same canvas in a new process.
fn restored(from: &Engine<Canvas>) -> Engine<Canvas> {
    let mut state = vec![];
    assert!(from.save(&mut state));
    let mut engine = Engine::new(Canvas::default(), from.settings().clone());
    let mut inventory = copy(from.live(), from.accepted());
    let sent = copy(from.live(), from.accepted());
    // A grab ends with the process that knew of it. Nothing else does.
    inventory.release();
    let expected = inventory.accepted().clone();
    assert_eq!(engine.restore(sent, &state).unwrap(), &expected);
    let mut again = vec![];
    assert!(engine.save(&mut again));
    assert_eq!(again, state);
    engine
}

#[test]
fn windows_open_near_the_corner_and_the_view_moves_over_them() {
    let mut engine = pair();
    let (first, second) = ((CORNER, CORNER), (2 * CORNER, 2 * CORNER));
    assert_eq!((corner(&engine, 1), corner(&engine, 2)), (first, second));
    let size = slot(engine.accepted(), 1).map(|s| (s.width + 6, s.height + 6, s.border));
    assert_eq!(size, Some((SIZE.0, SIZE.1, 3)));
    assert_eq!(engine.accepted().focus(), Some(WindowId(2)));

    for (dir, by) in [
        (Direction::Right, (-STEP, 0)),
        (Direction::Down, (-STEP, -STEP)),
        (Direction::Left, (0, -STEP)),
        (Direction::Up, (0, 0)),
    ] {
        engine.dispatch([Event::Navigate(dir)]).unwrap();
        let at = |c: (i64, i64)| (c.0 + by.0, c.1 + by.1);
        let now = (corner(&engine, 1), corner(&engine, 2));
        assert_eq!(now, (at(first), at(second)), "after {dir:?}");
    }

    // A new window opens where the user looks, also far from the others.
    engine
        .dispatch([Event::Navigate(Direction::Right); 9])
        .unwrap();
    engine.dispatch([open(3)]).unwrap();
    assert_eq!(corner(&engine, 3), (3 * CORNER, 3 * CORNER));
    assert_eq!(engine.accepted().focus(), Some(WindowId(3)));
}

#[test]
fn a_window_out_of_sight_has_no_focus_until_it_returns() {
    let mut engine = pair();
    let right = [Event::Navigate(Direction::Right); 4];
    assert_eq!(engine.dispatch(right).unwrap().focus(), None);
    // It is still placed. The engine clips it away.
    let slot = slot(engine.accepted(), 2).unwrap();
    assert_eq!(slot.frame((slot.width, slot.height)), None);
    let left = [Event::Navigate(Direction::Left)];
    assert_eq!(engine.dispatch(left).unwrap().focus(), Some(WindowId(2)));

    // A bar can ask for any window. The view goes there.
    engine.dispatch(right).unwrap();
    let revealed = engine.dispatch([Event::Reveal(WindowId(1))]).unwrap();
    assert_eq!(revealed.focus(), Some(WindowId(1)));
    assert_eq!(corner(&engine, 1), (CORNER, CORNER));
    assert_eq!(corner(&engine, 2), (2 * CORNER, 2 * CORNER));
}

#[test]
fn the_focus_goes_to_the_highest_window_in_sight() {
    let mut engine = pair();
    engine.dispatch([open(3)]).unwrap();
    engine.dispatch([Event::Focus(WindowId(1))]).unwrap();
    assert_eq!(engine.accepted().stack(), [2, 3, 1].map(WindowId));
    engine.dispatch([close(1)]).unwrap();
    assert_eq!(engine.accepted().focus(), Some(WindowId(3)));
    // Nobody can see the last one, so nobody should type into it.
    engine
        .dispatch([Event::Navigate(Direction::Down); 4])
        .unwrap();
    engine.dispatch([open(4)]).unwrap();
    assert_eq!(engine.dispatch([close(4)]).unwrap().focus(), None);
}

#[test]
fn the_mouse_moves_one_window_and_it_comes_along_with_the_view() {
    let mut engine = pair();
    let (still, start) = (corner(&engine, 2), corner(&engine, 1));
    engine.dispatch([grab(&engine, 1, DragKind::Move)]).unwrap();
    assert_eq!(engine.accepted().grab(), Some(WindowId(1)));
    assert_eq!(engine.accepted().focus(), Some(WindowId(1)));
    let drag = |x, y| Event::Drag {
        id: WindowId(1),
        delta: (x, y),
    };
    // The deltas count from the press.
    engine.dispatch([drag(50, 10), drag(70, -20)]).unwrap();
    let moved = (start.0 + 70, start.1 - 20);
    assert_eq!((corner(&engine, 1), corner(&engine, 2)), (moved, still));

    engine.dispatch([Event::Navigate(Direction::Left)]).unwrap();
    assert_eq!(corner(&engine, 1), moved);
    assert_eq!(corner(&engine, 2), (still.0 + STEP, still.1));
    engine.dispatch([drag(71, -20)]).unwrap();
    assert_eq!(corner(&engine, 1), (moved.0 + 1, moved.1));

    engine.dispatch([Event::EndDrag(WindowId(1))]).unwrap();
    engine.dispatch([drag(500, 500)]).unwrap();
    assert_eq!(corner(&engine, 1), (moved.0 + 1, moved.1));
    let edges = DragKind::Resize(Edges::default());
    engine.dispatch([grab(&engine, 1, edges)]).unwrap();
    assert_eq!(engine.accepted().grab(), None);
}

#[test]
fn a_drag_begins_where_the_window_is_drawn() {
    let mut engine = pair();
    let id = WindowId(1);
    let still = corner(&engine, 1);
    // An animation has not brought it to its place yet.
    let target = slot(engine.accepted(), 1).unwrap();
    let (x, y) = target.origin();
    let begin = Event::BeginDrag {
        sample: target.with_origin((x + 90, y + 30)),
        moving: true,
        kind: DragKind::Move,
        grip: (5, 5),
    };
    let delta = (10, 0);
    engine.dispatch([begin, Event::Drag { id, delta }]).unwrap();
    assert_eq!(corner(&engine, 1), (still.0 + 100, still.1 + 30));
}

#[test]
fn a_far_drag_is_exact_and_ends_out_of_sight() {
    let mut engine = pair();
    let (id, start) = (WindowId(1), corner(&engine, 1));
    engine.dispatch([grab(&engine, 1, DragKind::Move)]).unwrap();
    let delta = (i32::MAX, 0);
    engine.dispatch([Event::Drag { id, delta }]).unwrap();
    assert_eq!(corner(&engine, 1), (start.0 + i64::from(i32::MAX), start.1));
    assert_eq!(engine.accepted().grab(), None);
}

#[test]
fn a_window_that_cannot_have_the_focus_takes_it_from_nobody() {
    let mut engine = pair();
    let panel = |id| Window {
        focusable: false,
        ..Window::new(WindowId(id))
    };
    engine
        .dispatch([Event::Change(Change::Open(panel(3)))])
        .unwrap();
    assert_eq!(engine.accepted().focus(), Some(WindowId(2)));
    // The view goes to it, and takes a held window along.
    engine
        .dispatch([Event::Navigate(Direction::Right); 9])
        .unwrap();
    engine.dispatch([open(4)]).unwrap();
    engine.dispatch([grab(&engine, 4, DragKind::Move)]).unwrap();
    let held = corner(&engine, 4);
    engine.dispatch([Event::Reveal(WindowId(3))]).unwrap();
    assert_eq!(corner(&engine, 3), (CORNER, CORNER));
    assert_eq!(corner(&engine, 4), held);
    assert_eq!(engine.accepted().focus(), Some(WindowId(4)));
}

#[test]
fn a_window_belongs_to_the_display_that_shows_most_of_it() {
    let mut engine = pair();
    let right = Rect {
        x: AREA.x + AREA.width,
        ..AREA
    };
    engine.dispatch([display(2, right)]).unwrap();
    let on = |engine: &Engine<Canvas>| match engine.accepted().target(WindowId(1)) {
        Some(Target::Placed(output, _)) => output.0,
        other => panic!("{other:?}"),
    };
    assert_eq!(on(&engine), 1);
    engine.dispatch([grab(&engine, 1, DragKind::Move)]).unwrap();
    let delta = (700, 0);
    let id = WindowId(1);
    engine.dispatch([Event::Drag { id, delta }]).unwrap();
    assert_eq!(on(&engine), 2);
    assert_eq!(engine.accepted().active(), Some(OutputId(2)));
    // Without that display it is out of sight, and keeps its place.
    let gone = Change::Disconnect(OutputId(2));
    engine.dispatch([Event::Change(gone)]).unwrap();
    assert_eq!(on(&engine), 1);
    assert_eq!(corner(&engine, 1), (CORNER + 700, CORNER));
}

struct Random(u64);
impl Random {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }
    fn pick<T: Copy>(&mut self, items: &[T]) -> Option<T> {
        (!items.is_empty()).then(|| items[self.below(items.len() as u64) as usize])
    }
}

fn window(r: &mut Random, id: WindowId) -> Window {
    let size = |r: &mut Random| [0, 1, 300, 900, i32::MAX][r.below(5) as usize];
    Window {
        id,
        parent: None,
        hints: SizeHints {
            min_width: size(r),
            max_height: size(r),
            width: size(r),
            height: size(r),
            ..SizeHints::default()
        },
        focusable: r.below(8) != 0,
    }
}

fn output(r: &mut Random, id: u64) -> Output {
    let area = Rect {
        x: r.below(4) as i32 * 1500 - 1500,
        y: 0,
        width: r.below(2000) as i32,
        height: 1 + r.below(1200) as i32,
    };
    // A bar can take a part, or everything.
    let usable = Rect {
        y: 30,
        height: area.height - 30,
        ..area
    };
    let usable = Some(usable).filter(|u| u.width > 0 && u.height > 0 && r.below(5) != 0);
    Output {
        id: OutputId(id),
        area,
        usable,
    }
}

/// One thing that a host could report now.
fn event(r: &mut Random, now: &Engine<Canvas>, step: u64, held: Option<WindowId>) -> Event<()> {
    let directions = [
        Direction::Left,
        Direction::Right,
        Direction::Up,
        Direction::Down,
    ];
    let windows = now.live().windows();
    let outputs = now.live().outputs();
    let w = r.pick(windows).map(|w| w.id);
    let o = r.pick(outputs).map(|o| o.id);
    if let Some(id) = held
        && r.below(3) != 0
    {
        // Far enough to leave every display, and after a few times also i32.
        let far = [0, 1, -90, 400, 400, -300, i32::MIN, i32::MAX];
        let delta = (r.pick(&far).unwrap(), r.pick(&far).unwrap());
        return Event::Drag { id, delta };
    }
    match (r.below(20), w, o) {
        (0 | 1, ..) => Event::OpenWith(window(r, WindowId(step)), ()),
        (2, ..) => Event::Change(Change::Open(window(r, WindowId(step)))),
        (3 | 4, Some(id), _) => Event::Change(Change::Close(id)),
        (5, Some(id), _) => Event::Change(Change::Update(window(r, id))),
        (6, ..) if outputs.len() < 3 => Event::Change(Change::Connect(output(r, step))),
        (7, _, Some(id)) => Event::Change(Change::Output(output(r, id.0))),
        (8, _, Some(id)) => Event::Change(Change::Disconnect(id)),
        (9, Some(id), _) => Event::Reveal(id),
        (10 | 11, Some(id), _) => Event::Focus(id),
        // Without these abilities, the WM never hears of them.
        (12, Some(id), _) if step.is_multiple_of(4) => Event::Maximize(id, true),
        (12, Some(id), _) => Event::Minimize(id),
        (13 | 14, Some(id), _) if held.is_none() => match now.accepted().focus() {
            // Most others are out of sight, where no mouse can hold them.
            Some(id) => grab(now, id.0, DragKind::Move),
            None => Event::Reveal(id),
        },
        (17, ..) if held.is_some() => Event::EndDrag(held.unwrap()),
        _ => Event::Navigate(r.pick(&directions).unwrap()),
    }
}

/// What holds after every step, beyond the checks of the engine.
fn check(engine: &Engine<Canvas>, at: &str) {
    let (live, accepted) = (engine.live(), engine.accepted());
    let usable = live.outputs().iter().any(|o| o.usable.is_some());
    assert_eq!(accepted.active().is_some(), usable, "{at}");
    assert_eq!(accepted.targets().len(), live.windows().len(), "{at}");
    for target in accepted.targets() {
        let placed = matches!(target, Target::Placed(..));
        assert_eq!(placed, usable, "{at}, {target:?}");
    }
    if let Some(id) = accepted.focus() {
        assert_eq!(accepted.stack().last(), Some(&id), "{at}");
        assert!(live.window(id).unwrap().focusable, "{at}");
    }
    assert!(accepted.groups().is_empty());
}

#[test]
fn a_restored_canvas_decides_the_same_as_one_that_never_crashed() {
    // So that the sequences cannot quietly miss what they are for.
    let (mut blind, mut focused, mut beyond) = (0, 0, 0);
    let (mut moved, mut crashed) = (0, 0);
    for seed in 1..=60 {
        let mut r = Random(seed * 0x9e37_79b9);
        let mut original = Engine::new(Canvas::default(), SETTINGS);
        let mut other = Engine::new(Canvas::default(), SETTINGS);
        let mut held = None;
        for step in 1..=300 {
            let event = event(&mut r, &original, 2 * step, held);
            let at = format!("seed {seed}, step {step}, {event:?}");
            original.dispatch([event]).expect(&at);
            other.dispatch([event]).expect(&at);
            assert_eq!(original.accepted(), other.accepted(), "{at}");
            check(&original, &at);
            // The host ends a drag that the WM no longer knows.
            held = original.accepted().grab();
            moved += usize::from(held.is_some() && matches!(event, Event::Drag { .. }));
            blind += usize::from(original.accepted().active().is_none());
            focused += usize::from(original.accepted().focus().is_some());
            beyond += original
                .accepted()
                .targets()
                .iter()
                .filter(|t| matches!(t, Target::Placed(_, s) if s.outer_rect().is_none()))
                .count();
            if r.below(6) == 0 {
                other = restored(&other);
                // A drag ends with the process that knew of it.
                if let Some(id) = held.take() {
                    crashed += 1;
                    original.dispatch([Event::EndDrag(id)]).unwrap();
                }
                // The host repeats what changed since the last decision, at once. One
                // decision after each change could stack the windows in another order.
                let first = original.live().windows().first().map(|w| w.id);
                let close = first.map(|id| Event::Change(Change::Close(id)));
                let open = Event::OpenWith(window(&mut r, WindowId(2 * step + 1)), ());
                let batch = || close.into_iter().chain([open]);
                original.dispatch(batch()).expect(&at);
                other.dispatch(batch()).expect(&at);
                assert_eq!(original.accepted(), other.accepted(), "crash after {at}");
            }
        }
    }
    for (what, count) in [
        ("without a display", blind),
        ("with a focus", focused),
        ("beyond i32", beyond),
        ("with a drag that went on", moved),
        ("with a crash during a drag", crashed),
    ] {
        assert!(count > 100, "only {count} steps {what}");
    }
}

#[test]
fn damaged_state_is_refused() {
    let engine = pair();
    let mut state = vec![];
    assert!(engine.save(&mut state));
    let load = |state: &[u8], without: Option<u64>| {
        let mut from = copy(engine.live(), engine.accepted());
        if let Some(id) = without {
            from.apply(Change::Close(WindowId(id))).unwrap();
        }
        let mut engine = Engine::new(Canvas::default(), SETTINGS);
        engine.restore(from, state).map(|_| ())
    };
    assert_eq!(load(&state, None), Ok(()));
    for end in 0..state.len() {
        assert!(load(&state[..end], None).is_err(), "{end} bytes");
    }
    let longer = [&state[..], &[0]].concat();
    assert!(load(&longer, None).is_err());
    // It belongs to other windows.
    for id in [1, 2] {
        assert!(load(&state, Some(id)).is_err());
    }
}

/// The canvas with one mistake in what it decides.
struct Wrong {
    canvas: Canvas,
    mistake: Option<fn(&mut Decision, &Live)>,
}

impl Wm for Wrong {
    type Command = ();
    type Placement = ();
    type Settings = Settings;
    fn initialize(&mut self, live: &Live, past: &Past, s: &Settings) -> Result<(), &'static str> {
        self.canvas.initialize(live, past, s)
    }
    fn update(&mut self, now: Now<'_, Settings>, event: Event<()>) -> Result<bool, &'static str> {
        self.canvas.update(now, event)
    }
    fn decide(&mut self, now: Now<'_, Settings>, out: &mut Decision) -> Result<(), &'static str> {
        let live = now.live;
        let Some(mistake) = self.mistake else {
            return self.canvas.decide(now, out);
        };
        mistake(out, live);
        Ok(())
    }
}

fn place(id: u64, area: Rect, x: i64) -> Target {
    let at = (i64::from(area.x) + x, i64::from(area.y));
    let slot = Slot::at(WindowId(id), area, at, (300, 200), 0, true);
    Target::Placed(OutputId(1), slot)
}

#[test]
fn a_wrong_decision_is_refused_and_the_last_good_one_stays() {
    type Mistake = fn(&mut Decision, &Live);
    let wrong: [(&str, Mistake, Invalid); 9] = [
        (
            "a window that does not exist",
            |out, _| out.target(place(9, AREA, 0)),
            Invalid::Window(WindowId(9)),
        ),
        (
            "one window twice",
            |out, _| {
                out.target(place(1, AREA, 0));
                out.target(place(1, AREA, 50));
            },
            Invalid::Duplicate(WindowId(1)),
        ),
        (
            "more places than windows",
            |out, _| (1..=3).for_each(|id| out.target(place(id, AREA, 0))),
            Invalid::TooManyTargets,
        ),
        (
            "an area that the display does not have",
            |out, _| {
                let taller = Rect {
                    height: AREA.height + 1,
                    ..AREA
                };
                out.target(place(1, taller, 0));
            },
            Invalid::Geometry(WindowId(1)),
        ),
        (
            "a display that does not exist",
            |out, _| {
                if let Target::Placed(_, slot) = place(1, AREA, 0) {
                    out.target(Target::Placed(OutputId(7), slot));
                }
            },
            Invalid::Output(OutputId(7)),
        ),
        (
            "the focus out of sight",
            |out, _| {
                out.active = Some(OutputId(1));
                out.focus = Some(WindowId(1));
                out.target(place(1, AREA, i64::from(AREA.width)));
            },
            Invalid::Focus(WindowId(1)),
        ),
        (
            "the focus on a display that is not in use",
            |out, _| {
                out.focus = Some(WindowId(1));
                out.target(place(1, AREA, 0));
            },
            Invalid::Focus(WindowId(1)),
        ),
        (
            "a stack without one of the windows",
            |out, _| out.restack(&[WindowId(1)]),
            Invalid::Stack,
        ),
        (
            "a stack with one window twice",
            |out, _| out.restack(&[WindowId(1), WindowId(1)]),
            Invalid::Stack,
        ),
    ];
    for (what, mistake, expected) in wrong {
        let canvas = Canvas::default();
        let mut engine = Engine::new(
            Wrong {
                canvas,
                mistake: None,
            },
            SETTINGS,
        );
        let events = [display(1, AREA), open(1), open(2)];
        let good = engine.dispatch(events).unwrap().clone();
        assert_eq!(good.focus(), Some(WindowId(2)));

        // The engine owns its WM, so a new one takes over with the mistake.
        let inventory = copy(engine.live(), engine.accepted());
        let wm = Wrong {
            canvas: Canvas::default(),
            mistake: Some(mistake),
        };
        let mut engine = Engine::from_inventory(wm, SETTINGS, inventory);
        let moved = Event::Navigate(Direction::Right);
        let refused = engine.dispatch([moved]).map(|_| ());
        assert_eq!(refused, Err(Error::Invalid(expected)), "{what}");
        assert_eq!(engine.accepted(), &good, "{what}");
        // It gets no second chance. A host starts a new one.
        assert_eq!(engine.finish().map(|_| ()), Err(Error::Failed), "{what}");
    }
}
