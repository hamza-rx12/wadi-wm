use wadi_engine::{
    Change::*, Group, Invalid, Inventory, Output as Screen, OutputId as O, Rect, Slot, Target,
    Window, WindowId as W,
};

const AREA: Rect = Rect {
    x: -800,
    y: -10,
    width: 800,
    height: 600,
};
fn screen(n: u64) -> Screen {
    Screen {
        id: O(n),
        area: AREA,
        usable: Some(AREA),
    }
}
fn tile(n: u64, x: i32) -> Slot {
    Slot::new(
        W(n),
        AREA,
        Rect {
            x,
            y: 0,
            width: 200,
            height: 100,
        },
        2,
        true,
    )
    .unwrap()
}

#[test]
fn a_wrong_workspace_leaves_the_whole_decision_untouched() {
    let mut inv = Inventory::default();
    for n in 1..=2 {
        inv.apply(Connect(screen(n))).unwrap();
    }
    inv.apply(Open(Window::new(W(1)))).unwrap();
    let space = |output, number, name: &str| Group {
        output: O(output),
        number,
        name: name.into(),
        shown: number == 1,
    };
    let target = Target::Placed(O(1), tile(1, -700));
    let long = "a".repeat(Group::NAME);
    // The same number on two outputs is fine, in any order.
    let good = [space(2, 1, ""), space(1, 7, &long), space(1, 1, "web")];
    let sorted = [good[2].clone(), good[1].clone(), good[0].clone()];
    let result = inv.publish(&[target], None, Some(O(1)), Some(W(1)), false, &good);
    assert_eq!(result.unwrap().groups(), sorted);
    let hidden = [Target::Hidden(W(1))];
    for (bad, number) in [
        (space(1, 7, "again"), 7),
        (space(1, 0, ""), 0),
        (space(1, 2, &format!("{long}a")), 2),
        (space(1, 2, "a\0"), 2),
    ] {
        let list = [good[1].clone(), bad];
        assert_eq!(
            inv.publish(&hidden, None, Some(O(2)), None, false, &list),
            Err(Invalid::Workspace(O(1), number))
        );
    }
    assert_eq!(
        inv.publish(&hidden, None, None, None, false, &[space(3, 1, "")]),
        Err(Invalid::Workspace(O(3), 1))
    );
    let many: Vec<_> = (0..=Group::LIMIT as u32)
        .map(|n| space(1, n + 1, ""))
        .collect();
    assert_eq!(
        inv.publish(&hidden, None, None, None, false, &many),
        Err(Invalid::TooManyWorkspaces)
    );
    let kept = inv.accepted();
    assert_eq!(
        (kept.groups(), kept.targets()),
        (&sorted[..], &[target][..])
    );
    // Without a report there are none, and an output takes its own along.
    inv.apply(Disconnect(O(1))).unwrap();
    assert_eq!(inv.accepted().groups(), &sorted[2..]);
    assert!(
        inv.publish(&[], None, None, None, false, &[])
            .unwrap()
            .groups()
            .is_empty()
    );
}

#[test]
fn partial_updates_validate_the_whole_scene_before_publication() {
    use Target::*;
    let mut inv = Inventory::default();
    inv.apply(Connect(screen(1))).unwrap();
    for n in 1..=3 {
        inv.apply(Open(Window::new(W(n)))).unwrap();
    }
    let targets = [
        Placed(O(1), tile(1, -700)),
        Placed(O(1), tile(2, -650)),
        Placed(O(1), tile(3, 90)),
    ];
    let order = [W(3), W(1), W(2)];
    let active = Some(O(1));
    let focus = Some(W(2));
    assert_eq!(
        inv.publish(&targets[..2], None, active, focus, false, &[]),
        Err(Invalid::Missing(W(3)))
    );
    inv.publish(&targets, Some(&order), active, focus, false, &[])
        .unwrap();
    inv.publish(&[], None, active, focus, false, &[]).unwrap();
    let edit = Hidden(W(1));
    let mut bad = tile(2, -650);
    bad.width = i32::MAX;
    let mut zero = bad;
    zero.width = 0;
    // The engine looks where the focus is. Sums that wrap around at the ends of
    // i64 must neither panic nor show it.
    let far = |end| tile(2, -650).with_origin((end, end));
    for end in [
        Hidden(W(9)),
        edit,
        Placed(O(2), tile(2, -650)),
        Placed(O(1), bad),
        Placed(O(1), zero),
        Placed(O(1), far(i64::MIN)),
        Placed(O(1), far(i64::MAX)),
    ] {
        assert!(
            inv.publish(&[edit, end], None, active, focus, false, &[])
                .is_err()
        );
        assert_eq!(inv.accepted().targets(), targets);
    }
    for stack in [&[W(1), W(2)][..], &[W(1), W(2), W(1)], &[W(1), W(2), W(4)]] {
        assert!(
            inv.publish(&[edit], Some(stack), active, focus, false, &[])
                .is_err()
        );
        assert_eq!(inv.accepted().stack(), order);
        assert_eq!(inv.accepted().targets(), targets);
    }
    assert!(
        inv.publish(&[edit], None, active, Some(W(1)), false, &[])
            .is_err()
    );
    assert!(
        inv.publish(&[], None, active, Some(W(3)), false, &[])
            .is_err()
    );
    assert_eq!(inv.accepted().focus(), focus);
    inv.apply(Update(Window {
        focusable: false,
        ..Window::new(W(2))
    }))
    .unwrap();
    assert!(inv.publish(&[], None, active, focus, false, &[]).is_err());
    inv.publish(&[edit], None, active, None, false, &[])
        .unwrap();
    assert_eq!(inv.accepted().targets(), [edit, targets[1], targets[2]]);
    assert!(
        Slot::new(
            W(1),
            AREA,
            Rect {
                x: i32::MAX,
                ..AREA
            },
            0,
            false
        )
        .is_none()
    );
    assert!(Slot::new(W(1), AREA, AREA, i32::MAX, false).is_none());
    assert!(
        inv.apply(Output(Screen {
            usable: Some(Rect { x: 0, ..AREA }),
            ..screen(1)
        }))
        .is_err()
    );
}

#[test]
fn lifecycle_wins_over_rejected_edits_even_with_reused_wire_slots() {
    use Target::*;
    let mut inv = Inventory::default();
    let mut wires = [None; 12];
    let mut seed = 17u64;
    let mut output = None;
    let mut targets = Vec::new();
    for n in 1..=5000 {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        let wire = &mut wires[(seed >> 32) as usize % 12];
        if let Some(id) = wire.take() {
            inv.apply(Close(id)).unwrap();
            assert!(inv.apply(Open(Window::new(id))).is_err());
        }
        inv.apply(Open(Window::new(W(n)))).unwrap();
        if seed & 1 == 0 {
            inv.apply(Close(W(n))).unwrap();
        } else {
            *wire = Some(W(n));
        }
        if seed & 4 != 0 {
            if let Some(id) = output.take() {
                inv.apply(Disconnect(id)).unwrap();
            } else {
                inv.apply(Connect(screen(n))).unwrap();
                output = Some(O(n));
            }
        }
        assert!(
            inv.publish(&[Hidden(W(0))], None, output, None, false, &[])
                .is_err()
        );
        assert_eq!(inv.live().windows().len(), wires.iter().flatten().count());
        for id in inv.accepted().stack() {
            assert!(wires.contains(&Some(*id)));
        }
        for t in inv.accepted().targets() {
            assert!(wires.contains(&Some(t.id())));
            if let Placed(o, _) = t {
                assert_eq!(Some(*o), output);
            }
        }
        targets.clear();
        for &id in wires.iter().flatten() {
            assert!(inv.live().window(id).is_some());
            targets.push(output.map_or(Hidden(id), |o| Placed(o, tile(id.0, -500))));
        }
        inv.publish(&targets, None, output, None, false, &[])
            .unwrap();
    }
}
