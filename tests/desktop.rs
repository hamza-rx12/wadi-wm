use std::collections::BTreeSet;
use wadi::{
    desktop::{
        Desktop,
        OutputAction::{Focus, MoveWindow, MoveWorkspace},
        OutputId as Out, Placement,
        WorkspaceStep::{Down, Up},
        neighboring_output,
    },
    layout::{Direction, Options, Rect, SizeHints, WindowId as Id},
};

const AREA: Rect = Rect {
    x: 0,
    y: 0,
    width: 800,
    height: 600,
};

#[test]
fn restore_viewports_and_focus_independently() {
    let mut d = Desktop::default();
    d.connect(Out(1));
    d.connect(Out(2));
    let inspect = |d: &mut Desktop, output| {
        let mut visible = vec![];
        d.arrange(
            output,
            Rect {
                x: 0,
                y: 0,
                width: 1200,
                height: 800,
            },
            Options::default(),
            |s| {
                if s.frame((s.width, s.height)).is_some() {
                    visible.push(s.id);
                }
            },
        );
        visible
    };
    for i in 1..=3 {
        d.insert(Id(i));
    }
    assert_eq!(inspect(&mut d, Out(1)), [Id(2), Id(3)]);
    d.navigate(Direction::Left);
    d.select(4, false);
    d.insert(Id(4));
    assert_eq!(inspect(&mut d, Out(1)), [Id(4)]);
    d.next_output(MoveWindow);
    assert_eq!(d.focused(), Some(Id(4)));
    assert_eq!(inspect(&mut d, Out(2)), [Id(4)]);
    assert!(inspect(&mut d, Out(1)).is_empty());
    assert!(!d.focus(Id(1)));
    d.next_output(Focus);
    d.select(1, false);
    assert_eq!(d.focused(), Some(Id(2)));
    assert_eq!(inspect(&mut d, Out(1)), [Id(2), Id(3)]);
    assert!(d.focus(Id(4)));
    assert_eq!(d.active_output(), Some(Out(2)));
    assert!(d.focus(Id(3)));
    assert!(d.focus(Id(1)));
    assert_eq!(inspect(&mut d, Out(1)), [Id(1), Id(2)]);
}

#[test]
fn unplug_preserves_colliding_numbers_and_parks_last_output() {
    let mut d = Desktop::default();
    for n in 1..=2 {
        d.connect(Out(n));
        if n > 1 {
            d.next_output(Focus);
        }
        d.insert(Id(n));
        d.select(2, false);
        d.insert(Id(n + 2));
    }
    assert!(d.disconnect(Out(2)));
    assert_eq!(d.focused(), Some(Id(4)));
    assert_eq!(d.number(), 3);
    assert!(d.disconnect(Out(1)));
    assert_eq!(d.active_output(), None);
    assert!(d.remove(Id(1)));
    assert!(d.connect(Out(5)));
    assert_eq!(d.focused(), Some(Id(4)));
    assert!(d.cycle_workspace(true));
    assert_eq!(d.focused(), Some(Id(2)));
    assert!(d.cycle_workspace(true));
    assert_eq!(d.focused(), Some(Id(3)));
    assert!(d.cycle_workspace(false));
    assert_eq!(d.focused(), Some(Id(2)));
}

#[test]
fn directional_outputs_use_edges_then_distance_and_alignment_without_wrap() {
    use Direction::*;
    let rect = |x, y, width, height| Rect {
        x,
        y,
        width,
        height,
    };
    let origin = rect(-800, 0, 800, 600);
    let screens = [
        (Out(1), origin),
        (Out(2), rect(0, 0, 400, 200)),
        (Out(3), rect(0, 200, 400, 200)),
        (Out(4), rect(-800, -900, 600, 900)),
        (Out(5), rect(-1200, 100, 300, 500)),
        (Out(6), rect(5, 605, 600, 600)),
        (Out(7), rect(-1700, 0, 500, 600)),
    ];
    for (direction, expected) in [(Right, 3), (Up, 4), (Left, 5), (Down, 6)] {
        assert_eq!(
            neighboring_output(origin, direction, screens),
            Some(Out(expected))
        );
        assert_eq!(
            neighboring_output(origin, direction, screens.into_iter().rev()),
            Some(Out(expected))
        );
    }
    let below = rect(-800, 1800, 800, 600);
    assert_eq!(
        neighboring_output(origin, Down, [screens[5], (Out(8), below)]),
        Some(Out(8))
    );
    assert_eq!(neighboring_output(below, Down, screens), None);
    assert_eq!(
        neighboring_output(origin, Right, [(Out(9), rect(0, 0, 0, 1))]),
        None
    );
    let low = rect(i32::MIN, i32::MIN, 1, 1);
    let high = rect(i32::MAX, i32::MAX, 1, 1);
    assert_eq!(
        neighboring_output(low, Right, [(Out(2), high)]),
        Some(Out(2))
    );
    assert_eq!(
        neighboring_output(high, Left, [(Out(1), low)]),
        Some(Out(1))
    );
}

#[test]
fn targeting_a_monitor_rejects_stale_targets_and_transfers_whole_workspaces() {
    let mut d = Desktop::default();
    for i in 1..=3 {
        d.connect(Out(i));
    }
    d.insert(Id(1));
    d.insert(Id(2));
    d.stack_left();
    d.disconnect(Out(2));
    assert!(!d.switch_output(Out(2), MoveWindow));
    assert!(!d.switch_output(Out(1), MoveWorkspace));
    assert_eq!(d.focused(), Some(Id(2)));
    assert!(d.switch_output(Out(3), Focus));
    assert!(!d.switch_output(Out(1), MoveWindow));
    assert!(!d.switch_output(Out(1), MoveWorkspace));
    d.insert(Id(3));
    assert!(d.switch_output(Out(1), Focus));
    assert!(d.switch_output(Out(3), MoveWorkspace));
    assert_eq!((d.number(), d.focused()), (2, Some(Id(2))));
    assert!(d.navigate(Direction::Up));
    assert_eq!(d.focused(), Some(Id(1)));
    assert!(d.switch_output(Out(1), MoveWindow));
    assert_eq!(d.focused(), Some(Id(1)));
    d.switch_output(Out(3), Focus);
    assert_eq!(d.focused(), Some(Id(2)));
    d.select(1, false);
    assert_eq!(d.focused(), Some(Id(3)));
}

#[test]
fn revealing_a_window_switches_to_its_workspace_on_its_own_display() {
    let mut d = Desktop::default();
    d.connect(Out(1));
    d.connect(Out(2));
    let away = d.active_output();
    d.insert(Id(1));
    d.toggle_floating();
    d.insert(Id(2));
    d.select(3, false);
    d.insert(Id(3));
    // A click only reaches what is visible.
    assert!(!d.focus(Id(1)));
    let other = if away == Some(Out(1)) { Out(2) } else { Out(1) };
    d.switch_output(other, Focus);
    d.insert(Id(4));
    let number = d.number();
    assert!(!d.reveal(Id(9)));
    assert_eq!((d.active_output(), d.focused()), (Some(other), Some(Id(4))));
    assert!(d.reveal(Id(1)));
    assert_eq!((d.active_output(), d.focused()), (away, Some(Id(1))));
    assert!(d.reveal(Id(3)));
    assert_eq!((d.number(), d.focused()), (3, Some(Id(3))));
    // Only the display of that window changed.
    assert!(d.reveal(Id(4)));
    assert_eq!((d.active_output(), d.number()), (Some(other), number));
    assert!(!d.reveal(Id(4)));
}

#[test]
fn vertical_navigation_stops_after_one_empty_space_and_keeps_numbers_stable() {
    let mut d = Desktop::default();
    d.connect(Out(1));
    d.connect(Out(2));
    assert!(!d.step_workspace(Up, false));
    assert!(!d.step_workspace(Down, false));
    d.insert(Id(1));
    d.select(5, false);
    d.insert(Id(2));
    assert!(d.step_workspace(Down, false));
    assert_eq!((d.number(), d.focused()), (6, None));
    assert!(!d.step_workspace(Down, false));
    assert!(!d.step_workspace(Up, true));
    assert_eq!(d.number(), 6);
    assert!(d.step_workspace(Up, false));
    assert_eq!(d.focused(), Some(Id(2)));
    assert!(d.step_workspace(Up, false));
    assert_eq!(d.focused(), Some(Id(1)));
    assert!(!d.step_workspace(Up, false));
    d.select(3, false);
    assert!(d.step_workspace(Down, false));
    assert_eq!(d.number(), 5);
    d.next_output(Focus);
    assert!(!d.step_workspace(Down, false));
    d.insert(Id(3));
    assert!(d.step_workspace(Down, true));
    assert_eq!((d.number(), d.focused()), (2, Some(Id(3))));
    assert!(d.step_workspace(Up, true));
    assert_eq!((d.number(), d.focused()), (1, Some(Id(3))));
    d.next_output(Focus);
    assert_eq!((d.number(), d.focused()), (5, Some(Id(2))));
    d.select(u32::MAX, true);
    assert!(!d.step_workspace(Down, false));
    assert!(d.cycle_workspace(true));
    assert_eq!(d.number(), 1);
    assert!(d.cycle_workspace(false));
    assert_eq!(d.number(), u32::MAX);
}

/// Visit every reported workspace. Together they hold each window once, and
/// only a shown one is empty.
fn check_workspaces(d: &Desktop, windows: &BTreeSet<Id>, outputs: &BTreeSet<u64>) {
    let listed: Vec<_> = d.workspaces().collect();
    let shown: Vec<_> = listed.iter().filter(|w| w.2).map(|w| w.0.0).collect();
    assert_eq!(shown.len(), outputs.len());
    assert_eq!(&shown.into_iter().collect::<BTreeSet<_>>(), outputs);
    let mut found = Vec::new();
    for (output, number, shown) in listed {
        let mut d = d.clone();
        let here = d.active_output() == Some(output) && d.number() == number;
        assert_eq!(d.show(output, number), !here);
        assert_eq!((d.active_output(), d.number()), (Some(output), number));
        let before = found.len();
        d.arrange(output, AREA, Options::default(), |slot| found.push(slot.id));
        assert!(shown || found.len() > before);
    }
    if !outputs.is_empty() {
        found.sort_unstable();
        assert!(found.iter().eq(windows));
    }
}

#[test]
fn arbitrary_hotplug_and_movement_preserve_exact_membership() {
    let mut d = Desktop::default();
    let mut windows = BTreeSet::new();
    let mut outputs = BTreeSet::new();
    let mut state = 47u64;
    for step in 0..20_000 {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
        let id = Id((state >> 27) % 32);
        let output = (state >> 8) % 4;
        match (state >> 56) % 21 {
            0 => assert_eq!(d.insert(id), windows.insert(id)),
            1..=2 => {
                let placement = Placement {
                    workspace: Some(1 + (state as u32 % 9)),
                    floating: (state & 4 != 0).then_some(state & 2 != 0),
                    ..Placement::default()
                };
                assert_eq!(
                    d.open(id, Some(Id((state >> 16) % 32)), placement),
                    windows.insert(id)
                );
            }
            3..=5 => assert_eq!(d.remove(id), windows.remove(&id)),
            6 => assert_eq!(d.connect(Out(output)), outputs.insert(output)),
            7 => assert_eq!(d.disconnect(Out(output)), outputs.remove(&output)),
            8 => {
                d.next_output(Focus);
            }
            9 => {
                d.next_output(MoveWindow);
            }
            10 => {
                d.next_output(MoveWorkspace);
            }
            11 => {
                d.focus(id);
            }
            12 => {
                d.stack_left();
            }
            18 | 19 => {
                let step = if state & 1 == 0 { Up } else { Down };
                d.step_workspace(step, state & 2 != 0);
            }
            20 => {
                d.cycle_workspace(state & 1 != 0);
            }
            16 => {
                d.toggle_floating();
            }
            17 => {
                d.switch_layer();
            }
            13 => {
                d.split_right();
            }
            _ => {
                d.select(1 + (state as u32 % 9), state & 2 != 0);
            }
        }
        assert_eq!(d.windows().count(), windows.len(), "step {step}");
        assert_eq!(d.windows().collect::<BTreeSet<_>>(), windows);
        assert_eq!(d.active_output().is_none(), outputs.is_empty());
        if let Some(o) = d.active_output() {
            assert!(outputs.contains(&o.0));
        }
        if let Some(id) = d.focused() {
            assert!(windows.contains(&id));
        }
        if step % 8 == 0 {
            check_workspaces(&d, &windows, &outputs);
        }
    }
}

#[test]
fn a_bar_cannot_reach_a_workspace_that_is_gone() {
    let mut d = Desktop::default();
    d.connect(Out(1));
    d.connect(Out(2));
    d.insert(Id(1));
    d.select(4, false);
    let all = |d: &Desktop| d.workspaces().collect::<Vec<_>>();
    let before = [(Out(1), 4, true), (Out(1), 1, false), (Out(2), 1, true)];
    assert_eq!(all(&d), before);
    for (output, number) in [(1, 4), (1, 3), (1, 0), (2, 4), (3, 1)] {
        assert!(!d.show(Out(output), number));
    }
    assert_eq!(all(&d), before);
    // Already shown, but on the other display.
    assert!(d.show(Out(2), 1));
    assert_eq!(d.active_output(), Some(Out(2)));
    // Workspace 4 was empty, so leaving it ends it.
    assert!(d.show(Out(1), 1));
    assert_eq!(d.focused(), Some(Id(1)));
    assert_eq!(all(&d), [(Out(1), 1, true), (Out(2), 1, true)]);
}

#[test]
fn carrying_a_tile_preserves_preferences_across_stacks_workspaces_and_scales() {
    use wadi::layout::Size;

    let mut d = Desktop::default();
    d.connect(Out(1));
    d.connect(Out(2));
    d.insert(Id(1));
    d.insert(Id(2));
    d.stack_left();
    d.set_width(Some(Size::Ratio(750)));
    d.set_height(Some(Size::Pixels(300)));

    let inspect = |d: &mut Desktop, width, height| {
        let mut sizes = vec![];
        d.arrange(
            d.active_output().unwrap(),
            Rect {
                x: 0,
                y: 0,
                width,
                height,
            },
            Options {
                gap: 0,
                margin: 0,
                border: 0,
                ..Options::default()
            },
            |s| sizes.push((s.id, s.width, s.height)),
        );
        sizes
    };
    assert_eq!(
        inspect(&mut d, 800, 600),
        [(Id(1), 600, 300), (Id(2), 600, 300)]
    );
    assert!(d.select(2, true));
    assert_eq!(inspect(&mut d, 800, 600), [(Id(2), 600, 300)]);
    assert!(d.next_output(MoveWindow));
    assert_eq!(inspect(&mut d, 400, 200), [(Id(2), 300, 200)]);
    assert!(d.next_output(MoveWindow));
    assert_eq!(inspect(&mut d, 800, 600), [(Id(2), 600, 300)]);
    assert!(d.select(1, false));
    assert_eq!(inspect(&mut d, 800, 600), [(Id(1), 600, 600)]);
}

#[test]
fn hints_constrain_only_floats_and_preserve_the_preferred_rectangle() {
    let mut desktop = Desktop::default();
    desktop.connect(Out(1));
    desktop.insert(Id(1));
    desktop.open(Id(2), Some(Id(1)), Placement::default());
    let area = Rect {
        x: -1000,
        y: 30,
        width: 1000,
        height: 700,
    };
    let hints = SizeHints {
        min_width: 200,
        min_height: 500,
        max_width: 300,
        max_height: 0,
        ..SizeHints::default()
    };
    let inspect = |d: &mut Desktop, area, hints| {
        let mut slots = Vec::new();
        d.arrange_with_hints(
            Out(1),
            area,
            Options::default(),
            |id| {
                assert_eq!(id, Id(2));
                hints
            },
            |slot| slots.push(slot),
        );
        assert_eq!(slots.len(), 2);
        slots
    };
    let own = SizeHints {
        width: 240,
        height: 380,
        ..SizeHints::default()
    };
    let natural = inspect(&mut desktop, area, own)[1];
    assert_eq!((natural.width, natural.height), (240, 380));
    let original = inspect(&mut desktop, area, SizeHints::default());
    let limited = inspect(&mut desktop, area, hints);
    assert_eq!(original[0], limited[0]);
    assert_eq!(
        limited[1].local_rect(),
        Some(Rect {
            x: 348,
            y: 98,
            width: 304,
            height: 504
        })
    );
    let frame = limited[1].frame((300, 500)).unwrap();
    assert_eq!((frame.x, frame.y), (-650, 130));
    assert_eq!(original, inspect(&mut desktop, area, SizeHints::default()));

    desktop.set_position(690, 40);
    let moved = inspect(&mut desktop, area, hints);
    assert_eq!(moved[1].local_rect().unwrap().x, 690);
    let small = Rect {
        width: 190,
        height: 120,
        ..area
    };
    let clipped = inspect(&mut desktop, small, hints);
    assert_eq!(
        clipped[1].local_rect(),
        Some(Rect {
            x: 0,
            y: 0,
            width: 190,
            height: 120
        })
    );
    assert_eq!(moved, inspect(&mut desktop, area, hints));
}

#[test]
fn floating_navigation_preserves_the_selected_stack() {
    let mut d = Desktop::default();
    d.connect(Out(1));
    for n in 1..=3 {
        d.insert(Id(n));
    }
    assert!(d.stack_left()); // [1] [2, 3], with 3 selected
    for n in 4..=6 {
        d.insert(Id(n));
        assert!(d.toggle_floating());
    }

    assert!(d.navigate(Direction::Left));
    assert_eq!(d.focused(), Some(Id(5)));
    assert!(!d.shift(Direction::Left));
    assert!(!d.stack_left());
    assert!(!d.split_right());
    assert!(!d.stack_or_split(Direction::Right));

    assert!(d.switch_layer());
    assert_eq!(d.focused(), Some(Id(3)));
    assert!(d.navigate(Direction::Up));
    assert_eq!(d.focused(), Some(Id(2)));
    assert!(d.switch_layer());
    assert_eq!(d.focused(), Some(Id(5)));
    assert!(d.navigate(Direction::Right));
    assert_eq!(d.focused(), Some(Id(6)));
}

#[test]
fn floats_retain_geometry_when_transferred_and_remain_reachable() {
    use wadi::layout::Size;
    let mut d = Desktop::default();
    d.connect(Out(1));
    d.connect(Out(2));
    d.insert(Id(1));
    d.insert(Id(2));
    d.toggle_floating();
    d.set_position(810, 640);
    d.set_width(Some(Size::Pixels(400)));
    d.set_height(Some(Size::Pixels(300)));
    d.switch_layer();
    assert_eq!(d.focused(), Some(Id(1)));
    d.switch_layer();
    assert_eq!(d.focused(), Some(Id(2)));
    d.next_output(MoveWindow);
    let mut slots = vec![];
    let area = Rect {
        x: -500,
        y: 200,
        width: 500,
        height: 400,
    };
    d.arrange(Out(2), area, Options::default(), |s| slots.push(s));
    assert_eq!(slots.len(), 1);
    assert!(slots[0].floating);
    assert_eq!(
        slots[0].local_rect(),
        Some(Rect {
            x: 100,
            y: 100,
            width: 400,
            height: 300
        })
    );
    d.next_output(MoveWindow);
    d.arrange(
        Out(1),
        Rect {
            width: 2000,
            height: 1000,
            ..area
        },
        Options::default(),
        |s| slots.push(s),
    );
    assert_eq!(slots[2].local_rect().unwrap().x, 810);
    d.remove(Id(2));
    assert_eq!(d.focused(), Some(Id(1)));
    d.toggle_floating();
    assert_eq!(d.focused(), Some(Id(1)));
    d.toggle_floating();
    assert_eq!(d.focused(), Some(Id(1)));
}

#[test]
fn dialogs_follow_live_parents_and_return_focus_without_crossing_workspaces() {
    use wadi::layout::Size;
    let mut d = Desktop::default();
    d.connect(Out(1));
    d.connect(Out(2));
    d.select(4, false);
    d.insert(Id(1));
    d.insert(Id(2));
    d.select(1, false);
    d.next_output(Focus);
    d.insert(Id(3));

    let size = Placement {
        width: Some(Size::Ratio(500)),
        height: Some(Size::Pixels(240)),
        ..Placement::default()
    };
    assert!(d.open(Id(4), Some(Id(1)), size));
    assert_eq!((d.active_output(), d.number()), (Some(Out(1)), 4));
    assert_eq!(d.focused(), Some(Id(4)));
    let area = Rect {
        x: 0,
        y: 0,
        width: 800,
        height: 600,
    };
    let mut slots = vec![];
    d.arrange(Out(1), area, Options::default(), |s| slots.push(s));
    assert_eq!(slots.len(), 3);
    assert!(slots[2].floating);
    assert_eq!(
        slots[2].local_rect(),
        Some(Rect {
            x: 200,
            y: 180,
            width: 400,
            height: 240
        })
    );
    assert!(d.close(Id(4), Some(Id(1))));
    assert_eq!(d.focused(), Some(Id(1)));

    let explicit = Placement {
        workspace: Some(7),
        floating: Some(false),
        ..size
    };
    assert!(d.open(Id(5), Some(Id(1)), explicit));
    assert_eq!(d.number(), 7);
    d.arrange(Out(1), area, Options::default(), |s| assert!(!s.floating));
    assert!(!d.open(Id(5), Some(Id(3)), Placement::default()));
    assert_eq!(d.active_output(), Some(Out(1)));
    assert!(d.close(Id(5), Some(Id(1))));
    assert_eq!(d.number(), 7);
    assert_eq!(d.focused(), None);

    assert!(d.open(Id(6), Some(Id(999)), Placement::default()));
    assert_eq!(d.number(), 7);
    assert_eq!(d.focused(), Some(Id(6)));
    assert!(!d.open(
        Id(7),
        None,
        Placement {
            workspace: Some(0),
            ..size
        }
    ));
    assert!(d.close(Id(1), None));
    assert_eq!(d.focused(), Some(Id(6)));
}

#[test]
fn ordered_edits_use_current_geometry_and_cancel_stale_drags() {
    use wadi::{
        desktop::{Axis::Horizontal, Command::*, DragKind},
        layout::Size,
        wm::Output,
    };
    let area = Rect {
        x: 0,
        y: 0,
        width: 1280,
        height: 720,
    };
    let right = Rect { x: 1280, ..area };
    let outputs = [
        Output {
            id: Out(1),
            area,
            usable: Some(area),
        },
        Output {
            id: Out(2),
            area: right,
            usable: Some(right),
        },
    ];
    let mut d = Desktop::default();
    d.connect(Out(1));
    d.connect(Out(2));
    d.insert(Id(1));
    d.insert(Id(2));
    let apply = |d: &mut Desktop, cmd| {
        d.command(
            cmd,
            Options::default(),
            &[500, 750],
            outputs.iter().copied(),
            |_| SizeHints::default(),
            None,
        )
    };
    let selected = |d: &mut Desktop| {
        let mut slot = None;
        d.arrange(Out(1), area, Options::default(), |s| {
            if s.id == Id(2) {
                slot = Some(s)
            }
        });
        slot.unwrap()
    };
    for cmd in [
        SetSize(Horizontal, Size::Pixels(400)),
        Resize(Horizontal, 64),
        Resize(Horizontal, 64),
    ] {
        assert!(apply(&mut d, cmd));
    }
    assert_eq!(selected(&mut d).width, 524);
    for width in [621, 938, 621] {
        assert!(apply(&mut d, CycleWidth { forward: true }));
        assert_eq!(selected(&mut d).width, width);
    }
    assert!(apply(&mut d, Stack));
    assert!(apply(&mut d, Split));
    assert!(!d.navigate(Direction::Right));
    let start = selected(&mut d);
    let (mut drag, changed) = d.begin_drag(start, false, DragKind::Move).unwrap();
    assert!(changed);
    assert!(apply(&mut d, Shift(Direction::Left)));
    let slot = selected(&mut d);
    assert_eq!(
        slot.local_rect().unwrap().x,
        start.local_rect().unwrap().x - 32
    );
    assert!(apply(
        &mut d,
        DirectionalOutput(Direction::Right, MoveWindow)
    ));
    assert_eq!(d.active_output(), Some(Out(2)));
    assert!(!d.drag_valid(&drag));
    assert!(!d.drag_motion(
        &mut drag,
        slot,
        (50, 10),
        Some(right),
        SizeHints::default(),
        2
    ));
}
