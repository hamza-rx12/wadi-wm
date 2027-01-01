//! Saving and restoring must be invisible to everything that follows.
#[path = "../examples/floating_rust/mod.rs"]
#[allow(dead_code)]
mod floating_rust;
use floating_rust as float;
use wadi::desktop::{Axis, Command, OutputAction, Placement, Scrolling, Settings, WorkspaceStep};
use wadi_engine::{
    Abilities, Accepted, Change, Direction, DragKind, Edges, Engine, Error, Event, Inventory, Live,
    Output, OutputId, Rect, Size, SizeHints, Target, Window, WindowId, Wm,
};

const CAN: Abilities = Abilities {
    maximize: true,
    minimize: true,
};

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

/// What a host sends to a new process.
fn copy(live: &Live, decisions: &Accepted) -> Inventory {
    let mut inventory = Inventory::default();
    for &o in live.outputs() {
        inventory.apply(Change::Connect(o)).unwrap();
    }
    for &w in live.windows() {
        inventory.apply(Change::Open(w)).unwrap();
    }
    inventory
        .publish(
            decisions.targets(),
            Some(decisions.stack()),
            decisions.active(),
            decisions.focus(),
            decisions.grab().is_some(),
            decisions.groups(),
        )
        .unwrap();
    inventory
}

fn restored<P: Wm + Default>(from: &Engine<P>) -> Engine<P>
where
    P::Settings: Clone,
{
    let mut state = vec![];
    assert!(from.save(&mut state));
    let mut engine = Engine::new(P::default(), from.settings().clone()).with_abilities(CAN);
    let decisions = engine
        .restore(copy(from.live(), from.accepted()), &state)
        .unwrap();
    assert_eq!(decisions, from.accepted());
    let mut again = vec![];
    assert!(engine.save(&mut again));
    assert_eq!(again, state);
    engine
}

fn replay<P: Wm + Default>(
    seed: u64,
    settings: P::Settings,
    command: impl Fn(&mut Random) -> P::Command,
    placement: impl Fn(&mut Random) -> P::Placement,
) where
    P::Settings: Clone,
    P::Command: Copy,
    P::Placement: Copy,
{
    let mut r = Random(seed);
    let mut original = Engine::new(P::default(), settings.clone()).with_abilities(CAN);
    let mut other = Engine::new(P::default(), settings).with_abilities(CAN);
    let (mut next, mut grab) = (0, None);
    for step in 0..400 {
        let windows: Vec<_> = original.live().windows().to_vec();
        let outputs: Vec<_> = original.live().outputs().to_vec();
        let parent = r.pick(&windows).map(|w| w.id).filter(|_| r.below(4) == 0);
        let window = |r: &mut Random, id| Window {
            id,
            parent: parent.filter(|p| *p != id),
            hints: SizeHints {
                min_width: r.below(900) as i32,
                max_height: r.below(3) as i32 * 200,
                ..SizeHints::default()
            },
            focusable: r.below(8) != 0,
        };
        next += 1;
        let event = match r.below(16) {
            0 | 1 => Event::OpenWith(window(&mut r, WindowId(next)), placement(&mut r)),
            2 => Event::Change(Change::Open(window(&mut r, WindowId(next)))),
            3 => match r.pick(&windows) {
                Some(w) => Event::Change(Change::Close(w.id)),
                None => continue,
            },
            4 => match r.pick(&windows) {
                Some(w) => Event::Change(Change::Update(window(&mut r, w.id))),
                None => continue,
            },
            5 if outputs.len() < 3 => {
                let area = Rect {
                    x: next as i32 * 2000,
                    y: 0,
                    width: 600 + r.below(1400) as i32,
                    height: 500 + r.below(700) as i32,
                };
                Event::Change(Change::Connect(Output {
                    id: OutputId(next),
                    area,
                    usable: (r.below(6) != 0).then_some(area),
                }))
            }
            6 if r.below(3) == 0 => match r.pick(&outputs) {
                Some(o) => Event::Change(Change::Disconnect(o.id)),
                None => continue,
            },
            7 | 8 => match r.pick(&windows) {
                Some(w) => match r.below(6) {
                    0 | 1 => Event::Maximize(w.id, r.below(3) != 0),
                    2 => Event::Minimize(w.id),
                    3 => Event::Reveal(w.id),
                    _ => Event::Focus(w.id),
                },
                None => continue,
            },
            9 => {
                let sample = original.accepted().focus().and_then(|id| {
                    match original.accepted().target(id) {
                        Some(Target::Placed(_, slot)) => Some(slot),
                        _ => None,
                    }
                });
                let (Some(sample), None) = (sample, grab) else {
                    continue;
                };
                grab = Some(sample.id);
                Event::BeginDrag {
                    sample,
                    moving: false,
                    kind: if r.below(2) == 0 {
                        DragKind::Move
                    } else {
                        DragKind::Resize(Edges {
                            left: true,
                            bottom: true,
                            ..Edges::default()
                        })
                    },
                    grip: (r.below(400) as i32, r.below(300) as i32),
                }
            }
            10 | 11 if grab.is_some() => Event::Drag {
                id: grab.unwrap(),
                delta: (r.below(400) as i32 - 200, r.below(400) as i32 - 200),
            },
            12 if grab.is_some() => Event::EndDrag(grab.take().unwrap()),
            _ => match r.below(3) {
                0 => Event::Navigate(
                    r.pick(&[
                        Direction::Left,
                        Direction::Right,
                        Direction::Up,
                        Direction::Down,
                    ])
                    .unwrap(),
                ),
                _ => Event::Command(command(&mut r)),
            },
        };
        original.dispatch([event]).unwrap();
        other.dispatch([event]).unwrap();
        assert_eq!(
            original.accepted(),
            other.accepted(),
            "seed {seed}, step {step}, {}",
            describe(&event)
        );
        if r.below(3) == 0 {
            // A grab dies with the process that held it.
            if let Some(id) = grab.take() {
                original.dispatch([Event::EndDrag(id)]).unwrap();
                other.dispatch([Event::EndDrag(id)]).unwrap();
            }
            other = restored(&other);
        }
    }
}

fn describe<C, P>(event: &Event<C, P>) -> &'static str {
    match event {
        Event::OpenWith(..) => "open with placement",
        Event::Change(_) => "change",
        Event::Focus(_) | Event::Reveal(_) => "focus",
        Event::Maximize(..) | Event::Minimize(_) => "maximize or minimize",
        Event::Navigate(_) => "navigate",
        Event::Command(_) => "command",
        _ => "drag",
    }
}

fn scrolling_command(r: &mut Random) -> Command {
    use Command::*;
    let side = r.pick(&[Direction::Left, Direction::Right]).unwrap();
    let axis = r.pick(&[Axis::Horizontal, Axis::Vertical]).unwrap();
    let step = r.pick(&[WorkspaceStep::Up, WorkspaceStep::Down]).unwrap();
    let to = [
        OutputAction::Focus,
        OutputAction::MoveWindow,
        OutputAction::MoveWorkspace,
    ];
    let to = r.pick(&to).unwrap();
    let flag = r.below(2) == 0;
    let number = 1 + r.below(4) as u32;
    let by = r.below(300) as i32 - 150;
    let size = [Size::Ratio(333), Size::Pixels(500)];
    let size = r.pick(&size).unwrap();
    r.pick(&[
        Shift(side),
        Shift(Direction::Down),
        Stack,
        Split,
        StackOrSplit(side),
        Workspace {
            number,
            carry: flag,
        },
        CycleWorkspace { forward: flag },
        StepWorkspace { step, carry: flag },
        NextOutput(to),
        DirectionalOutput(side, to),
        Resize(axis, by),
        CycleWidth { forward: flag },
        SetSize(axis, size),
        ResetSize,
        ToggleFloating,
        SwitchLayer,
    ])
    .unwrap()
}

#[test]
fn scrolling_continues_from_any_point() {
    for seed in 1..=150 {
        replay::<Scrolling>(seed, Settings::default(), scrolling_command, |r| {
            Placement {
                workspace: (r.below(3) == 0).then(|| 1 + r.below(4) as u32),
                floating: (r.below(3) == 0).then_some(true),
                width: (r.below(3) == 0).then_some(Size::Ratio(420)),
                height: (r.below(3) == 0).then_some(Size::Pixels(300)),
            }
        });
    }
}

#[test]
fn floating_continues_from_any_point() {
    let settings = float::Settings::new(&[], 2).unwrap();
    for seed in 1..=150 {
        replay::<float::Floating>(
            seed,
            settings.clone(),
            |r| match r.below(9) {
                0 => float::Command::BringToFront,
                6 => float::Command::ToggleMaximized,
                7 => float::Command::Minimize,
                8 => float::Command::RestoreMinimized,
                1 | 2 => float::Command::MoveBy(r.below(200) as i32 - 100, 40),
                3 => float::Command::Workspace {
                    number: 1 + r.below(4) as u32,
                    carry: r.below(2) == 0,
                },
                4 => float::Command::CycleWorkspace {
                    forward: r.below(2) == 0,
                },
                _ => {
                    use OutputAction::*;
                    let action = r.pick(&[Focus, MoveWindow, MoveWorkspace]);
                    float::Command::NextOutput(action.unwrap())
                }
            },
            |_| (),
        );
    }
}

fn sample<P: Wm + Default>(settings: P::Settings) -> (Engine<P>, Vec<u8>) {
    let area = Rect {
        x: 0,
        y: 0,
        width: 1200,
        height: 700,
    };
    let mut engine = Engine::new(P::default(), settings).with_abilities(CAN);
    let connect = |id| {
        Event::Change(Change::Connect(Output {
            id: OutputId(id),
            area,
            usable: Some(area),
        }))
    };
    let open = |id| Event::Change(Change::Open(Window::new(WindowId(id))));
    engine
        .dispatch([connect(1), connect(2), open(1), open(2), open(3)])
        .unwrap();
    let mut state = vec![];
    assert!(engine.save(&mut state));
    (engine, state)
}

/// Any damage is refused or gives a complete, valid decision. Never a panic.
fn survive<P: Wm + Default>(settings: P::Settings)
where
    P::Settings: Clone,
{
    let (good, state) = sample::<P>(settings.clone());
    let inventory = || copy(good.live(), good.accepted());
    let load = |inventory: Inventory, bytes: &[u8]| {
        let mut engine = Engine::new(P::default(), settings.clone()).with_abilities(CAN);
        engine.restore(inventory, bytes).cloned()
    };
    for end in 0..state.len() {
        assert!(load(inventory(), &state[..end]).is_err(), "cut at {end}");
    }
    let longer = [&state[..], &[0]].concat();
    assert!(load(inventory(), &longer).is_err());
    for i in 0..state.len() {
        for byte in 0..=255 {
            let mut bad = state.clone();
            bad[i] = byte;
            if let Ok(d) = load(inventory(), &bad) {
                assert_eq!(d.targets().len(), 3);
            }
        }
    }
    let mut closed = inventory();
    closed.apply(Change::Close(WindowId(2))).unwrap();
    assert!(load(closed, &state).is_err());
    let mut opened = inventory();
    opened
        .apply(Change::Open(Window::new(WindowId(4))))
        .unwrap();
    assert!(load(opened, &state).is_err());
}

#[test]
fn damaged_state_is_refused_without_panicking() {
    survive::<Scrolling>(Settings::default());
    survive::<float::Floating>(float::Settings::new(&[], 2).unwrap());
    // Scrolling also remembers outputs.
    let (good, state) = sample::<Scrolling>(Settings::default());
    let mut unplugged = copy(good.live(), good.accepted());
    unplugged.apply(Change::Disconnect(OutputId(2))).unwrap();
    let mut engine = Engine::<Scrolling>::default();
    assert_eq!(
        engine.restore(unplugged, &state).unwrap_err(),
        Error::Policy("invalid saved state")
    );
    // A used engine cannot be overwritten.
    let (mut used, state) = sample::<Scrolling>(Settings::default());
    let inventory = copy(used.live(), used.accepted());
    assert_eq!(used.restore(inventory, &state).unwrap_err(), Error::Failed);
}
