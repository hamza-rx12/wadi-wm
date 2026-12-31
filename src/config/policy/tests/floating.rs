use super::LuaPolicy;
use crate::{config::Config, floating_rust};
use floating_rust::{Command::*, Floating, Settings, definition};
use wadi::{
    desktop::{DragKind, Edges, OutputAction, OutputId as O, Scrolling, scrolling_definition},
    layout::{Direction::*, Rect, Size, WindowId as W},
    wm::{
        Candidate,
        Change::*,
        Decisions, Engine, Event,
        Event::{Minimize, *},
        Home, Output, Policy, Target, Window,
        descriptor::{Binding, Source, Value, lookup},
    },
};

struct Pair {
    rust: Engine<Floating>,
    lua: Engine<LuaPolicy>,
    step: usize,
}

impl Pair {
    fn parts(distance: i64) -> (Settings, LuaPolicy, super::super::Settings) {
        let mut config = Config::load(Some("examples/floating.lua".as_ref())).unwrap();
        let (policy, settings) = *config.lua.take().unwrap();
        assert_eq!(policy.definition.schema().id(), "floating");
        assert_eq!(
            settings.options,
            definition().unwrap().schema().validate(&[]).unwrap()
        );
        let options = policy.lua.create_table().unwrap();
        // Small windows in whole pixels keep the expected rectangles readable.
        for (name, pixels) in [("default_width", 320), ("default_height", 200)] {
            let size = policy.lua.create_table().unwrap();
            size.set("pixels", pixels).unwrap();
            options.set(name, size).unwrap();
        }
        options.set("snap_distance", distance).unwrap();
        let settings = policy.settings(options, settings.border).unwrap();
        let rust = Settings::new(&settings.options, settings.border).unwrap();
        (rust, policy, settings)
    }

    fn new(distance: i64) -> Self {
        let (rust, policy, settings) = Self::parts(distance);
        Self {
            rust: Engine::new(Floating::default(), rust),
            lua: Engine::new(policy, settings),
            step: 0,
        }
    }

    /// Every window keeps its workspace while scrolling is in use.
    fn through_scrolling(&mut self, distance: i64) {
        let step = self.step;
        let native = |from| Candidate::new(Default::default(), from);
        let (scrolling, _) = native(1).switch(&self.rust, Scrolling::default()).unwrap();
        let (same, _) = native(2).switch(&self.lua, Scrolling::default()).unwrap();
        assert_eq!(scrolling.decisions(), same.decisions(), "step {step}");
        let (rust, policy, settings) = Self::parts(distance);
        let rust = Candidate::new(rust, ()).switch(&scrolling, Floating::default());
        let lua = Candidate::new(settings, ()).switch(&scrolling, policy);
        let next = Self {
            rust: rust.unwrap().0,
            lua: lua.unwrap().0,
            step,
        };
        let sorted = |mut homes: Vec<Home>| {
            homes.sort_by_key(|h| h.window);
            homes
        };
        let homes = sorted(self.rust.policy().homes());
        assert_eq!(homes.len(), self.rust.live().windows().len());
        let old = self.decisions();
        let minimized = |t: &Target| matches!(t, Target::Minimized(_));
        let away = old.targets().iter().any(minimized);
        for d in [scrolling.decisions(), next.decisions()] {
            assert_eq!(d.workspaces(), old.workspaces(), "step {step}");
            assert_eq!(d.active(), old.active(), "step {step}");
            // Scrolling shows a minimized window, which can take a free focus.
            if old.focus().is_some() || !away {
                assert_eq!(d.focus(), old.focus(), "step {step}");
            }
        }
        for found in [
            self.lua.policy().homes(),
            scrolling.policy().homes(),
            next.rust.policy().homes(),
            next.lua.policy().homes(),
        ] {
            assert_eq!(sorted(found), homes, "step {step}");
        }
        *self = next;
        self.dispatch([]);
    }

    fn decisions(&self) -> &Decisions {
        self.rust.decisions()
    }

    #[track_caller]
    fn dispatch<const N: usize>(&mut self, events: [Event<floating_rust::Command>; N]) {
        self.step += 1;
        let step = self.step;
        for event in events {
            let equivalent = match event {
                Change(c) => Change(c),
                Focus(id) => Focus(id),
                Reveal(id) => Reveal(id),
                Workspace(output, number) => Workspace(output, number),
                Navigate(d) => Navigate(d),
                BeginDrag {
                    sample,
                    moving,
                    kind,
                    grip,
                } => BeginDrag {
                    sample,
                    moving,
                    kind,
                    grip,
                },
                Maximize(id, on) => Maximize(id, on),
                Minimize(id) => Minimize(id),
                Drag { id, delta } => Drag { id, delta },
                EndDrag(id) => EndDrag(id),
                OpenWith(w, ()) => OpenWith(w, ()),
                Command(c) => {
                    let definition = definition().unwrap();
                    let mut names = definition.actions();
                    let found = names.find(|(_, command)| *command == c);
                    let (name, _) = found.expect("use a drag for arbitrary displacements");
                    let Some(Binding::Command(index)) = self
                        .lua
                        .policy()
                        .definition
                        .resolve(name, Source::Explicit)
                        .unwrap()
                    else {
                        panic!()
                    };
                    Command(index)
                }
            };
            assert_eq!(
                self.rust.push(event),
                self.lua.push(equivalent),
                "step {step} update {event:?}"
            );
        }
        let rust = self.rust.finish().unwrap();
        let lua = self.lua.finish().unwrap();
        assert_eq!(rust.active(), lua.active(), "step {step} active output");
        assert_eq!(rust.focus(), lua.focus(), "step {step} focus");
        assert_eq!(rust.stack(), lua.stack(), "step {step} stack");
        assert_eq!(
            rust.workspaces(),
            lua.workspaces(),
            "step {step} workspaces"
        );
        assert_eq!(
            rust.targets().len(),
            lua.targets().len(),
            "step {step} target count"
        );
        for (i, (left, right)) in rust.targets().iter().zip(lua.targets()).enumerate() {
            if let (Target::Placed(a, x), Target::Placed(b, y)) = (left, right) {
                assert_eq!(a, b, "step {step} target {i} output");
                assert_eq!(x.id, y.id, "step {step} target {i} id");
                assert_eq!(
                    x.work_area(),
                    y.work_area(),
                    "step {step} target {i} work area"
                );
                assert_eq!(x.border, y.border, "step {step} target {i} border");
                assert_eq!(x.floating, y.floating, "step {step} target {i} floating");
                assert_eq!(x.maximized, y.maximized, "step {step} target {i} maximized");
                let (r, s) = (x.outer_rect().unwrap(), y.outer_rect().unwrap());
                assert_eq!(r.x, s.x, "step {step} target {i} x");
                assert_eq!(r.y, s.y, "step {step} target {i} y");
                assert_eq!(r.width, s.width, "step {step} target {i} width");
                assert_eq!(r.height, s.height, "step {step} target {i} height");
            }
            assert_eq!(left, right, "step {step} target {i} visibility or ID");
        }
        assert_eq!(
            self.rust.live().windows(),
            self.lua.live().windows(),
            "step {step} live windows"
        );
    }
}

fn begin(id: u64, x: i32, origin: i32) -> Event<floating_rust::Command> {
    let area = output(1, origin).area;
    BeginDrag {
        sample: wadi::layout::Slot::new(
            W(id),
            area,
            Rect {
                x: area.x + x,
                y: area.y + x,
                width: 320,
                height: 200,
            },
            2,
            true,
        )
        .unwrap(),
        moving: false,
        kind: DragKind::Move,
        grip: (0, 0),
    }
}

fn output(id: u64, x: i32) -> Output {
    let area = Rect {
        x,
        y: 20,
        width: 800,
        height: 600,
    };
    Output {
        id: O(id),
        area,
        usable: Some(area),
    }
}

#[track_caller]
fn check(wm: &Pair, positions: &[(u64, i32, i32)], stack: &[u64], output: Option<u64>) {
    let batch = wm.decisions();
    let step = wm.step;
    let ids = positions.iter().map(|p| W(p.0)).collect::<Vec<_>>();
    assert_eq!(
        wm.rust
            .live()
            .windows()
            .iter()
            .map(|w| w.id)
            .collect::<Vec<_>>(),
        ids,
        "step {step} live IDs"
    );
    assert_eq!(batch.targets().len(), ids.len(), "step {step} count");
    assert_eq!(
        batch.stack(),
        stack.iter().copied().map(W).collect::<Vec<_>>(),
        "step {step} stack"
    );
    assert_eq!(batch.active(), output.map(O), "step {step} active");
    assert_eq!(
        batch.focus(),
        output.and_then(|_| stack.last().copied().map(W)),
        "step {step} focus"
    );
    for &(id, x, y) in positions {
        let target = batch.target(W(id)).unwrap();
        if let Some(o) = output {
            let Target::Placed(screen, slot) = target else {
                panic!()
            };
            assert_eq!(screen, O(o));
            assert_eq!(
                slot.work_area(),
                wm.rust.live().output(screen).unwrap().area
            );
            assert_eq!(
                slot.local_rect(),
                Some(Rect {
                    x,
                    y,
                    width: 320,
                    height: 200
                }),
                "step {step} window {id} rectangle"
            );
            assert_eq!((slot.border, slot.width, slot.height), (2, 316, 196));
            assert!(slot.frame((316, 196)).is_some());
        } else {
            assert_eq!(target, Target::Hidden(W(id)));
        }
    }
}

#[test]
fn replay_overlap_and_survivors() {
    let def = definition().unwrap();
    let native = scrolling_definition().unwrap();
    let schema = lookup(&[native.schema(), def.schema()], "floating_rust").unwrap();
    assert_eq!(
        schema.validate(&[]).unwrap(),
        [
            ("natural_size".into(), Value::Boolean(true)),
            ("default_width".into(), Value::Size(Size::Ratio(600))),
            ("default_height".into(), Value::Size(Size::Ratio(700))),
            ("snap_distance".into(), Value::Integer(12)),
        ]
    );
    let Some(Binding::Command(raise)) = def.resolve("bring_to_front", Source::Explicit).unwrap()
    else {
        panic!()
    };
    let mut wm = Pair::new(12);
    wm.dispatch([
        Change(Connect(output(1, -800))),
        Change(Connect(output(2, 0))),
    ]);
    check(&wm, &[], &[], Some(1));
    let mut pos = vec![];
    let mut order = vec![];
    for n in 1..=3 {
        wm.dispatch([Change(Open(Window::new(W(n))))]);
        pos.push((n, 40 * n as i32, 40 * n as i32));
        order.push(n);
        check(&wm, &pos, &order, Some(1));
    }
    let Some(Target::Placed(_, sample)) = wm.decisions().target(W(3)) else {
        panic!()
    };
    wm.dispatch([
        BeginDrag {
            sample,
            moving: false,
            kind: DragKind::Move,
            grip: (0, 0),
        },
        Drag {
            id: W(3),
            delta: (-5, 0),
        },
        Drag {
            id: W(3),
            delta: (-60, -40),
        },
        EndDrag(W(3)),
    ]);
    pos[2] = (3, 60, 80);
    check(&wm, &pos, &order, Some(1));
    wm.dispatch([Navigate(Right)]);
    check(&wm, &pos, &[1, 3, 2], Some(1));
    wm.dispatch([Navigate(Left)]);
    check(&wm, &pos, &[1, 2, 3], Some(1));
    wm.dispatch([Focus(W(1)), Command(raise)]);
    check(&wm, &pos, &[2, 3, 1], Some(1));
    wm.dispatch([Change(Close(W(1)))]);
    let pos = &pos[1..];
    check(&wm, pos, &[2, 3], Some(1));
    let targets = wm.decisions().targets().as_ptr();
    let lua_targets = wm.lua.decisions().targets().as_ptr();
    for _ in 0..20 {
        assert!(!wm.lua.dirty() && !wm.rust.dirty());
        wm.dispatch([]);
        assert_eq!(wm.decisions().targets().as_ptr(), targets);
        assert_eq!(wm.lua.decisions().targets().as_ptr(), lua_targets);
        check(&wm, pos, &[2, 3], Some(1));
    }
    wm.dispatch([Change(Disconnect(O(1)))]);
    check(&wm, pos, &[2, 3], Some(2));
    wm.dispatch([Change(Disconnect(O(2)))]);
    check(&wm, pos, &[2, 3], None);
    wm.dispatch([Change(Connect(output(3, 50)))]);
    check(&wm, pos, &[2, 3], Some(3));
}

#[test]
fn snap_threshold_is_inclusive_on_outer_edges() {
    for (distance, x, want) in [
        (12, 11, 0),
        (12, 12, 0),
        (12, 13, 13),
        (11, 12, 12),
        (0, 1, 1),
        (0, -1, 0),
        (12, 468, 480),
        (12, 467, 467),
    ] {
        let mut wm = Pair::new(distance);
        wm.dispatch([
            Change(Connect(output(1, 20))),
            Change(Open(Window::new(W(1)))),
            begin(1, 40, 20),
            Drag {
                id: W(1),
                delta: (x - 40, 348),
            },
            EndDrag(W(1)),
        ]);
        let y = if distance >= 12 { 400 } else { 388 };
        check(&wm, &[(1, want, y)], &[1], Some(1));
    }
}

#[test]
fn ties_use_lowest_id_and_content_hints_include_the_border() {
    let mut wm = Pair::new(12);
    let mut w = Window::new(W(1));
    wm.dispatch([
        Change(Connect(output(1, 0))),
        Change(Open(w)),
        Change(Open(Window::new(W(2)))),
        begin(2, 80, 0),
        Drag {
            id: W(2),
            delta: (-40, -40),
        },
        EndDrag(W(2)),
        Change(Open(Window::new(W(3)))),
        Navigate(Left),
    ]);
    assert_eq!(wm.decisions().focus(), Some(W(1)));
    w.hints.max_width = 100;
    w.hints.min_height = 280;
    wm.dispatch([Change(Update(w))]);
    let Some(Target::Placed(_, slot)) = wm.decisions().target(w.id) else {
        panic!()
    };
    assert_eq!((slot.width, slot.height, slot.border), (100, 280, 2));
    let mut tiny = output(1, 0);
    tiny.usable = Some(Rect {
        x: 30,
        y: 45,
        width: 1,
        height: 2,
    });
    wm.dispatch([Change(wadi::wm::Change::Output(tiny))]);
    let Some(Target::Placed(_, slot)) = wm.decisions().target(w.id) else {
        panic!()
    };
    assert_eq!((slot.width, slot.height, slot.border), (1, 2, 0));
}

#[test]
fn generated_moves_and_focus_changes() {
    let mut pair = Pair::new(12);
    pair.dispatch([Change(Connect(output(1, -800)))]);
    for id in 1..=10 {
        pair.dispatch([Change(Open(Window::new(W(id))))]);
    }
    let mut seed = 14_u32;
    for _ in 0..1024 {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        let id = W(1 + u64::from(seed >> 16) % 10);
        let event = match seed % 15 {
            0 => Focus(id),
            1 => Command(BringToFront),
            2 => Command(MoveBy(-32, 0)),
            3 => Command(MoveBy(32, 0)),
            4 => Navigate(Up),
            5 => Navigate(Down),
            6 => Navigate(Left),
            7 => Navigate(Right),
            8 => {
                let mut w = Window::new(id);
                w.focusable = seed & 256 == 0;
                w.hints.max_width = (seed >> 18) as i32 % 330;
                w.hints.width = (seed >> 24) as i32 % 900;
                w.hints.height = (seed >> 30) as i32 % 700;
                Change(Update(w))
            }
            12 => {
                Command([MoveBy(0, -32), MoveBy(0, 32), ResizeBy(64, 0)][(seed >> 20) as usize % 3])
            }
            13 => Command(
                [ResizeBy(-64, 0), ResizeBy(0, 64), ResizeBy(0, -64)][(seed >> 20) as usize % 3],
            ),
            10 | 11 => {
                let bit = |n: u32| seed >> n & 1 == 1;
                let Some(Target::Placed(_, sample)) = pair.decisions().target(id) else {
                    panic!()
                };
                pair.dispatch([BeginDrag {
                    sample,
                    moving: false,
                    kind: DragKind::Resize(Edges {
                        left: bit(20),
                        right: !bit(20) && bit(21),
                        top: bit(22),
                        bottom: !bit(22) && bit(23),
                    }),
                    grip: (0, 0),
                }]);
                let delta = (
                    (seed >> 8) as i32 % 700 - 350,
                    (seed >> 14) as i32 % 500 - 250,
                );
                pair.dispatch([Drag { id, delta }]);
                EndDrag(id)
            }
            _ => {
                let mut screen = output(1, -800);
                screen.usable.as_mut().unwrap().height = 1 + (seed >> 12) as i32 % 600;
                Change(wadi::wm::Change::Output(screen))
            }
        };
        pair.dispatch([event]);
    }
}

#[test]
fn navigation_compares_large_distances_without_signed_overflow() {
    let mut pair = Pair::new(0);
    let area = Rect {
        x: 0,
        y: 0,
        width: i32::MAX,
        height: i32::MAX,
    };
    let screen = Output {
        id: O(1),
        area,
        usable: Some(area),
    };
    pair.dispatch([
        Change(Connect(screen)),
        Change(Open(Window::new(W(1)))),
        Change(Open(Window::new(W(2)))),
        Change(Open(Window::new(W(3)))),
    ]);
    let Some(Target::Placed(_, sample)) = pair.decisions().target(W(3)) else {
        panic!()
    };
    pair.dispatch([
        BeginDrag {
            sample,
            moving: false,
            kind: DragKind::Move,
            grip: (0, 0),
        },
        Drag {
            id: W(3),
            delta: (i32::MAX, i32::MAX),
        },
        EndDrag(W(3)),
        Focus(W(1)),
        Navigate(Right),
    ]);
    assert_eq!(pair.decisions().focus(), Some(W(2)));
}

fn placed(wm: &Pair, id: u64) -> (i32, i32, i32, i32) {
    let Some(Target::Placed(_, slot)) = wm.decisions().target(W(id)) else {
        panic!()
    };
    let r = slot.local_rect().unwrap();
    (r.x, r.y, r.width, r.height)
}

#[track_caller]
fn resize(wm: &mut Pair, id: u64, edges: Edges, deltas: &[(i32, i32)]) {
    let Some(Target::Placed(_, sample)) = wm.decisions().target(W(id)) else {
        panic!()
    };
    wm.dispatch([BeginDrag {
        sample,
        moving: false,
        kind: DragKind::Resize(edges),
        grip: (0, 0),
    }]);
    for &delta in deltas {
        wm.dispatch([Drag { id: W(id), delta }]);
    }
    wm.dispatch([EndDrag(W(id))]);
}

#[test]
fn every_edge_resizes_and_the_window_keeps_its_size() {
    let edges = |left, right, top, bottom| Edges {
        left,
        right,
        top,
        bottom,
    };
    let corner = edges(false, true, false, true);
    let mut wm = Pair::new(12);
    wm.dispatch([
        Change(Connect(output(1, -800))),
        Change(Open(Window::new(W(1)))),
        Change(Open(Window::new(W(2)))),
    ]);
    // Resizing raises. Deltas count from the press, not from each other.
    resize(&mut wm, 1, corner, &[(500, 9), (100, 50)]);
    assert_eq!(placed(&wm, 1), (40, 40, 420, 250));
    assert_eq!(wm.decisions().focus(), Some(W(1)));
    // The opposite edge stays, even past the smallest size.
    resize(&mut wm, 1, edges(true, false, true, false), &[(20, 10)]);
    assert_eq!(placed(&wm, 1), (60, 50, 400, 240));
    resize(
        &mut wm,
        1,
        edges(true, false, false, false),
        &[(i32::MAX, 0)],
    );
    assert_eq!(placed(&wm, 1), (428, 50, 32, 240));
    resize(&mut wm, 1, edges(true, false, false, false), &[(-300, 0)]);
    assert_eq!(placed(&wm, 1), (128, 50, 332, 240));
    // An edge stops at the border of the screen, or close to it.
    resize(&mut wm, 1, edges(true, false, false, false), &[(-117, 0)]);
    assert_eq!(placed(&wm, 1), (0, 50, 460, 240));
    resize(&mut wm, 1, edges(false, true, false, false), &[(330, 0)]);
    assert_eq!(placed(&wm, 1), (0, 50, 800, 240));
    resize(
        &mut wm,
        1,
        edges(false, false, false, true),
        &[(0, i32::MAX)],
    );
    assert_eq!(placed(&wm, 1), (0, 50, 800, 550));
    resize(&mut wm, 1, corner, &[(-300, -300)]);
    assert_eq!(placed(&wm, 1), (0, 50, 500, 250));
    // It outlives a smaller screen, and a move changes only the place.
    let mut small = output(1, -800);
    small.usable.as_mut().unwrap().width = 200;
    wm.dispatch([Change(wadi::wm::Change::Output(small))]);
    assert_eq!(placed(&wm, 1).2, 200);
    wm.dispatch([Change(wadi::wm::Change::Output(output(1, -800)))]);
    wm.dispatch([Command(MoveBy(32, 0))]);
    assert_eq!(placed(&wm, 1), (32, 50, 500, 250));
    // The same from the keyboard.
    wm.dispatch([Command(ResizeBy(64, 0)), Command(ResizeBy(0, -64))]);
    assert_eq!(placed(&wm, 1), (32, 50, 564, 186));
    wm.dispatch([
        Command(ResizeBy(-64, 0)),
        Command(ResizeBy(0, 64)),
        Command(MoveBy(0, 32)),
        Command(MoveBy(0, -32)),
    ]);
    assert_eq!(placed(&wm, 1), (32, 50, 500, 250));
    // Limits of the app hold during a resize.
    let mut w = Window::new(W(2));
    w.hints.max_width = 400;
    w.hints.min_height = 150;
    wm.dispatch([Change(Update(w))]);
    resize(&mut wm, 2, corner, &[(300, -300)]);
    assert_eq!(placed(&wm, 2), (80, 80, 404, 154));
    assert_eq!(placed(&wm, 1), (32, 50, 500, 250));
}

#[test]
fn a_window_opens_in_the_size_of_its_app_until_it_is_resized() {
    let mut wm = Pair::new(0);
    let mut w = Window::new(W(1));
    (w.hints.width, w.hints.height) = (240, 380);
    wm.dispatch([Change(Connect(output(1, 0))), Change(Open(w))]);
    let size = |wm: &Pair| {
        let Some(Target::Placed(_, slot)) = wm.decisions().target(W(1)) else {
            panic!()
        };
        (slot.width, slot.height)
    };
    assert_eq!(size(&wm), (240, 380));
    wm.dispatch([Command(ResizeBy(64, 0))]);
    assert_eq!(size(&wm), (304, 380));
}

#[test]
fn a_new_window_takes_a_share_of_the_screen_until_it_is_resized() {
    let mut wm = Pair::new(12);
    for lua in [false, true] {
        let defaults = definition().unwrap().schema().validate(&[]).unwrap();
        if lua {
            let mut config = Config::load(Some("examples/floating.lua".as_ref())).unwrap();
            let (policy, settings) = *config.lua.take().unwrap();
            wm.lua = Engine::new(policy, settings);
        } else {
            wm.rust = Engine::new(Floating::default(), Settings::new(&defaults, 2).unwrap());
        }
    }
    wm.dispatch([
        Change(Connect(output(1, 0))),
        Change(Open(Window::new(W(1)))),
    ]);
    assert_eq!(placed(&wm, 1), (40, 40, 480, 420));
    // A click on the edge is no resize.
    let right = Edges {
        right: true,
        ..Edges::default()
    };
    resize(&mut wm, 1, right, &[(0, 0)]);
    let mut wide = output(1, 0);
    wide.area.width = 1000;
    wide.usable = Some(wide.area);
    wm.dispatch([Change(wadi::wm::Change::Output(wide))]);
    assert_eq!(placed(&wm, 1), (40, 40, 600, 420));
}

/// Visit every reported workspace. Together they hold each window once.
#[track_caller]
fn tour(pair: &mut Pair) {
    let mut listed = pair.decisions().workspaces().to_vec();
    // A shown one can be empty, and ends when the tour leaves it.
    listed.sort_by_key(|w| !w.shown);
    let mut found = vec![];
    let mut empty = vec![];
    // These say where they are only when they return.
    let targets = pair.decisions().targets().iter();
    let away: Vec<_> = targets
        .filter(|t| matches!(t, Target::Minimized(_)))
        .map(|t| t.id())
        .collect();
    for w in &listed {
        pair.dispatch([Workspace(w.output, w.number)]);
        let d = pair.decisions();
        assert_eq!(d.active(), Some(w.output));
        let shown = d.workspaces().iter().filter(|w| w.shown);
        assert!(
            shown
                .map(|w| (w.output, w.number))
                .any(|at| at == (w.output, w.number))
        );
        let before = found.len();
        found.extend(d.targets().iter().filter_map(|t| match t {
            Target::Placed(output, slot) if *output == w.output => Some(slot.id),
            _ => None,
        }));
        if !w.shown && found.len() == before {
            empty.push((w.output, w.number));
        }
    }
    for id in &away {
        pair.dispatch([Reveal(*id)]);
        let d = pair.decisions();
        let mut shown = d.workspaces().iter().filter(|w| w.shown);
        let here = shown
            .find(|w| Some(w.output) == d.active())
            .map(|w| (w.output, w.number));
        empty.retain(|w| Some(*w) != here);
    }
    // One that takes no focus stays away.
    let live = pair.rust.live();
    if !away.iter().any(|id| !live.window(*id).unwrap().focusable) {
        assert_eq!(empty, [], "hidden ones without any window");
    }
    found.extend(away);
    found.sort_unstable();
    if !listed.is_empty() {
        let windows = pair.rust.live().windows().iter().map(|w| w.id);
        assert!(found.into_iter().eq(windows));
    }
}

#[test]
fn generated_workspaces_and_displays() {
    let (windows, outputs, drags, full, away) = generate(|_, _| {});
    let counts = (windows, outputs, drags, full, away);
    let enough = windows > 300 && outputs > 60 && drags > 100 && full > 1000 && away > 1000;
    assert!(enough, "{counts:?}");
}

#[test]
fn generated_workspaces_survive_other_window_managers() {
    let mut switches = 0;
    let (windows, outputs, _, full, away) = generate(|pair, step| {
        if step % 40 == 39 && !pair.rust.live().outputs().is_empty() {
            pair.through_scrolling(12);
            switches += 1;
        }
    });
    let counts = (windows, outputs, full, away, switches);
    let enough = windows > 300 && outputs > 60 && full > 200 && away > 1000 && switches > 100;
    assert!(enough, "{counts:?}");
}

/// Returns how many windows and displays came, and how often a window was
/// dragged, maximized and minimized.
fn generate(mut then: impl FnMut(&mut Pair, usize)) -> (u64, u64, usize, usize, usize) {
    let definition = definition().unwrap();
    let commands: Vec<_> = definition.actions().map(|(_, command)| command).collect();
    let mut pair = Pair::new(12);
    let (mut windows, mut outputs, mut drags) = (0, 0, 0);
    let (mut full, mut away) = (0, 0);
    let mut seed = 5_u64;
    for step in 0..6000 {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        let pick = |n: usize| (seed >> 33) as usize % n;
        let live = pair.rust.live();
        let id = match live.windows() {
            [] => W(1),
            all => all[pick(all.len())].id,
        };
        let count = live.windows().len();
        let mut all = live.windows().iter().map(|w| w.id);
        let held = all.find(|id| pair.rust.policy().dragging(*id));
        let event = match (seed >> 57) % 32 {
            0..=3 if count < 12 => {
                windows += 1;
                let mut w = Window::new(W(windows));
                w.parent = (pick(3) == 0).then_some(id);
                w.focusable = pick(7) != 0;
                if pick(5) == 0 {
                    w.hints.max_width = 700;
                }
                Change(Open(w))
            }
            4..=5 if count > 0 => Change(Close(id)),
            6 if live.outputs().len() < 4 => {
                outputs += 1;
                let mut o = output(outputs, 800 * outputs as i32);
                o.usable = o.usable.map(|area| Rect {
                    width: 800 - 150 * pick(5) as i32,
                    ..area
                });
                Change(Connect(o))
            }
            7 if !live.outputs().is_empty() => {
                Change(Disconnect(live.outputs()[pick(live.outputs().len())].id))
            }
            8..=9 => Focus(id),
            10..=11 => Reveal(id),
            12..=14 => Workspace(
                O(1 + pick(outputs.max(1) as usize) as u64),
                1 + pick(11) as u32,
            ),
            15 => Navigate([Left, Right, Up, Down][pick(4)]),
            16..=17 => match pair.decisions().target(id) {
                Some(Target::Placed(_, sample)) => BeginDrag {
                    sample,
                    moving: false,
                    kind: match pick(3) {
                        0 => DragKind::Move,
                        side => DragKind::Resize(Edges {
                            left: side == 1,
                            right: side == 2,
                            top: false,
                            bottom: true,
                        }),
                    },
                    grip: (pick(300) as i32, pick(200) as i32),
                },
                _ => Focus(id),
            },
            18..=20 => Drag {
                id: held.unwrap_or(id),
                delta: (pick(300) as i32 - 150, pick(200) as i32 - 100),
            },
            21 => held.map_or(Focus(id), EndDrag),
            22 => Maximize(id, pick(4) != 0),
            23 => Minimize(id),
            _ => Command(commands[pick(commands.len())]),
        };
        pair.dispatch([event]);
        let dragged = |id: W| {
            (
                pair.rust.policy().dragging(id),
                pair.lua.policy().dragging(id),
            )
        };
        for w in pair.rust.live().windows() {
            let (rust, lua) = dragged(w.id);
            assert_eq!(rust, lua, "step {step}, window {:?}", w.id);
            drags += usize::from(rust);
        }
        for target in pair.decisions().targets() {
            match target {
                Target::Placed(_, slot) => full += usize::from(slot.maximized),
                Target::Minimized(_) => away += 1,
                Target::Hidden(_) => {}
            }
        }
        if step % 60 == 0 {
            tour(&mut pair);
        }
        then(&mut pair, step);
    }
    (windows, outputs, drags, full, away)
}

#[test]
fn a_resize_ends_when_its_window_goes_to_another_display() {
    let mut pair = Pair::new(12);
    let mut narrow = output(2, 800);
    narrow.usable.as_mut().unwrap().width = 400;
    pair.dispatch([
        Change(Connect(output(1, 0))),
        Change(Connect(narrow)),
        Change(Open(Window::new(W(1)))),
        Command(floating_rust::Command::MoveBy(32, 0)),
    ]);
    // Far right on the wide display.
    let sample = |pair: &Pair| match pair.decisions().target(W(1)) {
        Some(Target::Placed(_, sample)) => sample,
        _ => panic!("hidden window"),
    };
    let grab = |pair: &mut Pair, kind| {
        let sample = sample(pair);
        pair.dispatch([BeginDrag {
            sample,
            moving: false,
            kind,
            grip: (0, 0),
        }]);
        assert!(pair.rust.policy().dragging(W(1)) && pair.lua.policy().dragging(W(1)));
    };
    grab(&mut pair, DragKind::Move);
    pair.dispatch([
        Drag {
            id: W(1),
            delta: (380, 0),
        },
        EndDrag(W(1)),
    ]);
    grab(
        &mut pair,
        DragKind::Resize(Edges {
            right: true,
            bottom: true,
            ..Edges::default()
        }),
    );
    pair.dispatch([Command(floating_rust::Command::NextOutput(
        OutputAction::MoveWindow,
    ))]);
    let before = placed(&pair, 1);
    // The old start is right of everything here.
    pair.dispatch([Drag {
        id: W(1),
        delta: (6, 6),
    }]);
    assert_eq!(placed(&pair, 1), before);
    assert!(!pair.rust.policy().dragging(W(1)) && !pair.lua.policy().dragging(W(1)));
}

#[test]
fn an_empty_workspace_has_no_window_for_the_next_shortcut() {
    let mut config = Config::load(Some("examples/floating.lua".as_ref())).unwrap();
    let schema = config.lua.as_ref().unwrap().0.definition.schema();
    let go = schema.actions().iter().position(|a| *a == "workspace_3");
    let mut active = crate::active::Active::new(&mut config);
    for event in [
        Change(Connect(output(1, 0))),
        Change(Open(Window::new(W(1)))),
    ] {
        active.push(event).unwrap();
    }
    active.finish().unwrap();
    assert_eq!(active.focus_before_actions(), Some(W(1)));
    let go = crate::active::Action::Lua(go.unwrap());
    active.push(Command(go)).unwrap();
    assert!(active.dirty());
    assert_eq!(active.focus_before_actions(), None);
}

#[test]
fn unplugging_a_display_with_many_workspaces_fits_the_budget_of_lua() {
    let mut pair = Pair::new(12);
    pair.dispatch([
        Change(Connect(output(1, 0))),
        Change(Connect(output(2, 800))),
    ]);
    for id in 1..=9 {
        pair.dispatch([
            Command(floating_rust::Command::Workspace {
                number: id,
                carry: false,
            }),
            Change(Open(Window::new(W(id.into())))),
        ]);
    }
    pair.dispatch([Workspace(O(2), 1)]);
    for id in 10..=18 {
        pair.dispatch([
            Command(floating_rust::Command::Workspace {
                number: id - 9,
                carry: false,
            }),
            Change(Open(Window::new(W(id.into())))),
        ]);
    }
    for id in 19..=200 {
        pair.dispatch([Change(Open(Window::new(W(id))))]);
    }
    pair.dispatch([Change(Disconnect(O(1)))]);
    let spaces = pair.decisions().workspaces();
    // Those of the other display keep their numbers, and 9 is shown.
    assert_eq!(
        spaces.iter().map(|w| w.number).collect::<Vec<_>>(),
        (1..=18).collect::<Vec<_>>()
    );
    assert!(spaces[8].shown);
    tour(&mut pair);
}

fn is_maximized(pair: &Pair, id: u64) -> bool {
    matches!(pair.decisions().target(W(id)), Some(Target::Placed(_, slot)) if slot.maximized)
}

#[test]
fn a_maximized_window_fills_the_screen_and_returns() {
    let mut pair = Pair::new(12);
    let mut small = Window::new(W(3));
    small.hints.max_width = 300;
    pair.dispatch([
        Change(Connect(output(1, 0))),
        Change(Open(Window::new(W(1)))),
        Change(Open(Window::new(W(2)))),
        Change(Open(small)),
    ]);
    let old = placed(&pair, 1);
    let full = output(1, 0).usable.unwrap();
    pair.dispatch([Maximize(W(1), true)]);
    assert!(is_maximized(&pair, 1));
    assert_eq!(
        placed(&pair, 1),
        (0, 0, full.width, full.height),
        "beside the bars and without a border"
    );
    // A bar can ask that of any window, which does not bring it forward.
    assert_eq!(pair.decisions().focus(), Some(W(3)));
    // One that cannot fill the screen refuses.
    pair.dispatch([Maximize(W(3), true)]);
    assert!(!is_maximized(&pair, 3));
    // Keys move nothing, but can shrink it.
    pair.dispatch([Focus(W(1)), Command(floating_rust::Command::MoveBy(32, 0))]);
    assert!(is_maximized(&pair, 1));
    // A bar appears.
    let mut bar = output(1, 0);
    let usable = bar.usable.as_mut().unwrap();
    usable.height -= 40;
    pair.dispatch([Change(wadi::wm::Change::Output(bar))]);
    assert_eq!(placed(&pair, 1).3, full.height - 40);
    pair.dispatch([Change(wadi::wm::Change::Output(output(1, 0)))]);
    pair.dispatch([Command(ToggleMaximized)]);
    assert_eq!((is_maximized(&pair, 1), placed(&pair, 1)), (false, old));
    pair.dispatch([Command(ToggleMaximized), Command(ResizeBy(-64, 0))]);
    let now = placed(&pair, 1);
    assert_eq!((is_maximized(&pair, 1), now.2), (false, full.width - 64));
}

#[test]
fn a_maximized_window_follows_the_pointer_in_its_old_size() {
    for (grip, expected) in [((400, 10), (260, 20)), ((790, 590), (274, 370))] {
        let mut pair = Pair::new(12);
        pair.dispatch([
            Change(Connect(output(1, 0))),
            Change(Open(Window::new(W(1)))),
            Maximize(W(1), true),
        ]);
        let Some(Target::Placed(_, sample)) = pair.decisions().target(W(1)) else {
            panic!("hidden window")
        };
        pair.dispatch([BeginDrag {
            sample,
            moving: false,
            kind: DragKind::Move,
            grip,
        }]);
        let drag = |delta| Drag { id: W(1), delta };
        // A click that shakes a little.
        pair.dispatch([drag((12, -12))]);
        assert!(is_maximized(&pair, 1));
        let pull = if grip.0 == 400 {
            (20, 20)
        } else {
            (-200, -120)
        };
        pair.dispatch([drag(pull)]);
        let (x, y, width, height) = placed(&pair, 1);
        assert_eq!((is_maximized(&pair, 1), width, height), (false, 320, 200));
        assert_eq!((x, y), expected, "held at {grip:?}");
        let held = (grip.0 + pull.0, grip.1 + pull.1);
        assert!((x..x + width).contains(&held.0) && (y..y + height).contains(&held.1));
        // Back where it started, it stays small.
        pair.dispatch([drag((0, 0)), EndDrag(W(1))]);
        assert!(!is_maximized(&pair, 1));
    }
}

#[test]
fn a_change_of_size_ends_the_drag() {
    let mut pair = Pair::new(12);
    pair.dispatch([
        Change(Connect(output(1, 0))),
        Change(Open(Window::new(W(1)))),
        Change(Open(Window::new(W(2)))),
    ]);
    let drag = |delta| Drag { id: W(2), delta };
    for (first, event) in [
        ((50, 0), Command(ToggleMaximized)),
        ((5, 0), Maximize(W(2), false)),
        ((50, 0), Maximize(W(2), true)),
    ] {
        let Some(Target::Placed(_, sample)) = pair.decisions().target(W(2)) else {
            panic!("hidden window")
        };
        pair.dispatch([BeginDrag {
            sample,
            moving: false,
            kind: DragKind::Move,
            grip: (sample.width * 9 / 10, 5),
        }]);
        // The other window does not matter to it.
        pair.dispatch([drag(first), Maximize(W(1), true), Maximize(W(1), false)]);
        let dragging = |pair: &Pair| {
            let both = [
                pair.rust.policy().dragging(W(2)),
                pair.lua.policy().dragging(W(2)),
            ];
            assert_eq!(both[0], both[1]);
            both[0]
        };
        assert!(dragging(&pair));
        pair.dispatch([event]);
        assert!(!dragging(&pair));
        let now = placed(&pair, 2);
        pair.dispatch([drag((first.0 + 1, 0)), EndDrag(W(2))]);
        assert_eq!(placed(&pair, 2), now, "it jumps");
    }
}

#[test]
fn a_maximized_window_that_no_longer_fits_has_its_normal_place() {
    let mut pair = Pair::new(12);
    let mut window = Window::new(W(1));
    pair.dispatch([Change(Connect(output(1, 0))), Change(Open(window))]);
    let old = placed(&pair, 1);
    pair.dispatch([Maximize(W(1), true)]);
    let full = placed(&pair, 1);
    window.hints.max_width = 500;
    pair.dispatch([Change(Update(window))]);
    assert_eq!((is_maximized(&pair, 1), placed(&pair, 1)), (false, old));
    // It moves like any other meanwhile.
    pair.dispatch([Command(floating_rust::Command::MoveBy(32, 0))]);
    assert_eq!(placed(&pair, 1).0, old.0 + 32);
    window.hints.max_width = 0;
    pair.dispatch([Change(Update(window))]);
    assert_eq!((is_maximized(&pair, 1), placed(&pair, 1)), (true, full));
}

#[test]
fn a_chosen_window_shows_itself_or_its_own_dialog() {
    let mut pair = Pair::new(12);
    let dialog = |id, parent| {
        let mut window = Window::new(W(id));
        window.parent = Some(W(parent));
        Change(Open(window))
    };
    pair.dispatch([
        Change(Connect(output(1, 0))),
        Change(Open(Window::new(W(1)))),
        dialog(2, 1),
        dialog(3, 1),
    ]);
    let focus = |pair: &Pair| pair.decisions().focus();
    // Both dialogs return, but the user wants this one.
    pair.dispatch([Minimize(W(1)), Reveal(W(2))]);
    assert_eq!(focus(&pair), Some(W(2)));
    pair.dispatch([Minimize(W(1)), Reveal(W(1))]);
    assert_eq!(focus(&pair), Some(W(2)), "the dialog in use");
    // One of them is on another workspace.
    pair.dispatch([
        Command(floating_rust::Command::Workspace {
            number: 2,
            carry: true,
        }),
        Minimize(W(2)),
        Reveal(W(1)),
    ]);
    assert_eq!(focus(&pair), Some(W(3)));
    placed(&pair, 1);
    pair.dispatch([Minimize(W(1)), Reveal(W(2))]);
    assert_eq!(focus(&pair), Some(W(2)));
}

#[test]
fn taking_over_many_windows_fits_the_budget_of_lua() {
    let mut pair = Pair::new(12);
    pair.dispatch([Change(Connect(output(1, 0)))]);
    for id in 1..=300 {
        let mut w = Window::new(W(id));
        w.parent = (id % 3 == 0).then(|| W(id - 1));
        pair.dispatch([Change(Open(w))]);
        if id % 5 == 0 {
            let number = 1 + (id / 5 % 9) as u32;
            pair.dispatch([Command(floating_rust::Command::Workspace {
                number,
                carry: false,
            })]);
        }
    }
    pair.through_scrolling(12);
}

#[test]
fn many_nested_dialogs_fit_the_budget_of_lua() {
    let mut pair = Pair::new(12);
    pair.dispatch([Change(Connect(output(1, 0)))]);
    for id in 1..=150 {
        let mut window = Window::new(W(id));
        window.parent = (id > 1).then(|| W(id - 1));
        pair.dispatch([Change(Open(window))]);
    }
    pair.dispatch([Minimize(W(150))]);
    assert_eq!(pair.decisions().focus(), None);
    pair.dispatch([Reveal(W(75))]);
    assert_eq!(pair.decisions().focus(), Some(W(150)));
}

#[test]
fn a_minimized_window_leaves_with_its_dialogs_and_returns_as_it_was() {
    let mut pair = Pair::new(12);
    let mut dialog = Window::new(W(2));
    dialog.parent = Some(W(1));
    pair.dispatch([
        Change(Connect(output(1, 0))),
        Change(Open(Window::new(W(1)))),
        Change(Open(dialog)),
        Change(Open(Window::new(W(3)))),
        Change(Open(Window::new(W(4)))),
        Focus(W(2)),
    ]);
    let before = placed(&pair, 2);
    let away = |pair: &Pair| -> Vec<u64> {
        let targets = pair.decisions().targets().iter();
        targets
            .filter(|t| matches!(t, Target::Minimized(_)))
            .map(|t| t.id().0)
            .collect()
    };
    pair.dispatch([Command(floating_rust::Command::Minimize)]);
    assert_eq!(
        (away(&pair), pair.decisions().focus()),
        (vec![1, 2], Some(W(4)))
    );
    // Nothing on the screen chooses it, and asking twice changes nothing.
    pair.dispatch([Focus(W(1)), Minimize(W(2)), Minimize(W(4))]);
    assert_eq!(
        (away(&pair), pair.decisions().focus()),
        (vec![1, 2, 4], Some(W(3)))
    );
    // The last one first, then the one before, also from another workspace.
    pair.dispatch([Command(RestoreMinimized)]);
    assert_eq!(
        (away(&pair), pair.decisions().focus()),
        (vec![1, 2], Some(W(4)))
    );
    let two = floating_rust::Command::Workspace {
        number: 2,
        carry: false,
    };
    pair.dispatch([Command(two), Command(RestoreMinimized)]);
    assert_eq!(
        (away(&pair), pair.decisions().focus()),
        (vec![], Some(W(2)))
    );
    assert_eq!(pair.decisions().stack(), [W(3), W(4), W(1), W(2)]);
    assert_eq!(placed(&pair, 2), before);
    pair.dispatch([Command(RestoreMinimized)]);
    // A dock chooses one of them.
    pair.dispatch([Minimize(W(2)), Reveal(W(1))]);
    assert_eq!(
        (away(&pair), pair.decisions().focus()),
        (vec![], Some(W(2)))
    );
    // A new dialog of a window that is away has to be seen.
    let mut question = Window::new(W(5));
    question.parent = Some(W(1));
    pair.dispatch([Minimize(W(1)), Change(Open(question))]);
    assert_eq!(
        (away(&pair), pair.decisions().focus()),
        (vec![], Some(W(5)))
    );
    // Whatever is left behind returns by itself.
    pair.dispatch([Minimize(W(1))]);
    let mut orphan = Window::new(W(2));
    orphan.parent = None;
    question.parent = None;
    pair.dispatch([
        Change(Update(orphan)),
        Change(Update(question)),
        Change(Close(W(1))),
    ]);
    assert_eq!(away(&pair), Vec::<u64>::new());
}
