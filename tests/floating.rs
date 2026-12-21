#[path = "../examples/floating_rust/mod.rs"]
mod floating_rust;

use floating_rust::{Command::*, Floating, Settings, definition};
use wadi::{
    desktop::{DragKind, OutputId as O, scrolling_definition},
    layout::{Direction::*, Rect, WindowId as W},
    wm::{
        Change::*,
        Engine,
        Event::*,
        Output, Target, Window,
        descriptor::{Binding, Source, Value, lookup},
    },
};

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

fn check(wm: &Engine<Floating>, positions: &[(u64, i32, i32)], stack: &[u64], output: Option<u64>) {
    let batch = wm.decisions();
    let ids = positions.iter().map(|p| W(p.0)).collect::<Vec<_>>();
    assert_eq!(
        wm.live().windows().iter().map(|w| w.id).collect::<Vec<_>>(),
        ids
    );
    assert_eq!(batch.targets().len(), ids.len());
    assert_eq!(
        batch.stack(),
        stack.iter().copied().map(W).collect::<Vec<_>>()
    );
    assert_eq!(batch.active(), output.map(O));
    assert_eq!(
        batch.focus(),
        output.and_then(|_| stack.last().copied().map(W))
    );
    for &(id, x, y) in positions {
        let target = batch.target(W(id)).unwrap();
        if let Some(o) = output {
            let Target::Placed(screen, slot) = target else {
                panic!()
            };
            assert_eq!(screen, O(o));
            assert_eq!(slot.work_area(), wm.live().output(screen).unwrap().area);
            assert_eq!(
                slot.local_rect(),
                Some(Rect {
                    x,
                    y,
                    width: 320,
                    height: 200
                })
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
        [("snap_distance".into(), Value::Integer(12))]
    );
    let Some(Binding::Command(raise)) = def.resolve("bring_to_front", Source::Explicit).unwrap()
    else {
        panic!()
    };
    let mut wm = Engine::new(Floating::default(), Settings::new(&[], 2).unwrap());
    wm.dispatch([
        Change(Connect(output(1, -800))),
        Change(Connect(output(2, 0))),
    ])
    .unwrap();
    let mut pos = vec![];
    let mut order = vec![];
    for n in 1..=3 {
        wm.dispatch([Change(Open(Window::new(W(n))))]).unwrap();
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
    ])
    .unwrap();
    pos[2] = (3, 60, 80);
    check(&wm, &pos, &order, Some(1));
    wm.dispatch([Navigate(Right)]).unwrap();
    check(&wm, &pos, &[1, 3, 2], Some(1));
    wm.dispatch([Navigate(Left)]).unwrap();
    check(&wm, &pos, &[1, 2, 3], Some(1));
    wm.dispatch([Focus(W(1)), Command(raise)]).unwrap();
    check(&wm, &pos, &[2, 3, 1], Some(1));
    wm.dispatch([Change(Close(W(1)))]).unwrap();
    let pos = &pos[1..];
    check(&wm, pos, &[2, 3], Some(1));
    let targets = wm.decisions().targets().as_ptr();
    for _ in 0..20 {
        wm.dispatch([]).unwrap();
        assert_eq!(wm.decisions().targets().as_ptr(), targets);
        check(&wm, pos, &[2, 3], Some(1));
    }
    wm.dispatch([Change(Disconnect(O(1)))]).unwrap();
    check(&wm, pos, &[2, 3], Some(2));
    wm.dispatch([Change(Disconnect(O(2)))]).unwrap();
    check(&wm, pos, &[2, 3], None);
    wm.dispatch([Change(Connect(output(3, 50)))]).unwrap();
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
        let settings =
            Settings::new(&[("snap_distance".into(), Value::Integer(distance))], 2).unwrap();
        let mut wm = Engine::new(Floating::default(), settings);
        wm.dispatch([
            Change(Connect(output(1, 20))),
            Change(Open(Window::new(W(1)))),
            Command(MoveBy(x - 40, 348)),
        ])
        .unwrap();
        let y = if distance >= 12 { 400 } else { 388 };
        check(&wm, &[(1, want, y)], &[1], Some(1));
    }
}

#[test]
fn ties_use_lowest_id_and_content_hints_include_the_border() {
    let mut wm = Engine::new(Floating::default(), Settings::new(&[], 2).unwrap());
    let mut w = Window::new(W(1));
    wm.dispatch([
        Change(Connect(output(1, 0))),
        Change(Open(w)),
        Change(Open(Window::new(W(2)))),
        Command(MoveBy(-40, -40)),
        Change(Open(Window::new(W(3)))),
        Navigate(Left),
    ])
    .unwrap();
    assert_eq!(wm.decisions().focus(), Some(W(1)));
    w.hints.max_width = 100;
    w.hints.min_height = 280;
    wm.dispatch([Change(Update(w))]).unwrap();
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
    wm.dispatch([Change(wadi::wm::Change::Output(tiny))])
        .unwrap();
    let Some(Target::Placed(_, slot)) = wm.decisions().target(w.id) else {
        panic!()
    };
    assert_eq!((slot.width, slot.height, slot.border), (1, 2, 0));
}
