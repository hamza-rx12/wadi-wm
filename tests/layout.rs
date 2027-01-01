use std::collections::BTreeSet;
use wadi::layout::{Options, Workspace};
use wadi_engine::{Direction::*, Rect, Size, SizeHints, Slot, WindowId as Id};

const AREA: Rect = Rect {
    x: -1000,
    y: 20,
    width: 1000,
    height: 720,
};

fn arrange(ws: &mut Workspace, area: Rect, options: Options) -> Vec<Slot> {
    let mut slots = vec![];
    ws.arrange(area, options, |slot| slots.push(slot));
    slots
}

#[test]
fn floating_limits_are_bounded_and_idempotent_even_for_conflicting_hints() {
    let values = [i32::MIN, -1, 0, 1, 2, 3, 37, 1080, i32::MAX];
    for min in values {
        for max in values {
            let hints = SizeHints {
                min_width: min,
                min_height: max,
                max_width: max,
                max_height: min,
                ..SizeHints::default()
            };
            for border in values {
                for width in values {
                    let (w, h) = hints.fit(width, 240, AREA, border);
                    assert!((1..=AREA.width).contains(&w));
                    assert!((1..=AREA.height).contains(&h));
                    assert_eq!(hints.fit(w, h, AREA, border), (w, h));
                }
            }
        }
    }
    let tiny = SizeHints {
        max_height: 7,
        ..SizeHints::default()
    };
    assert_eq!(tiny.fit(1, 800, AREA, 2), (1, 7));
    assert_eq!(tiny.fit(5, 800, AREA, 2), (5, 11));
}

#[test]
fn work_areas_intersect_in_global_coordinates_without_overflow() {
    let hint = Rect {
        x: -1200,
        y: 68,
        width: 1400,
        height: 900,
    };
    let expected = Some(Rect {
        y: 68,
        height: 672,
        ..AREA
    });
    assert_eq!(AREA.intersection(hint), expected);
    assert_eq!(hint.intersection(AREA), expected);
    assert_eq!(AREA.intersection(Rect { x: 0, ..AREA }), None);
    assert_eq!(AREA.intersection(Rect { height: -1, ..AREA }), None);
    let extreme = Rect {
        x: i32::MAX - 10,
        y: i32::MIN,
        ..AREA
    };
    assert_eq!(extreme.intersection(extreme), Some(extreme));
    assert_eq!(extreme.intersection(AREA), None);
}

#[test]
fn opening_and_closing_preserve_order_and_neighbor_focus() {
    let mut ws = Workspace::default();
    assert!(!ws.navigate(Left));
    ws.insert(Id(1));
    ws.insert(Id(2));
    ws.navigate(Left);
    ws.insert(Id(3));
    assert!(!ws.insert(Id(3)));
    assert_eq!(ws.windows().collect::<Vec<_>>(), [Id(1), Id(3), Id(2)]);
    ws.remove(Id(1));
    assert_eq!(ws.focused(), Some(Id(3)));
    ws.remove(Id(3));
    assert_eq!(ws.focused(), Some(Id(2)));
    assert!(!ws.remove(Id(3)));
    ws.remove(Id(2));
    assert_eq!(ws.focused(), None);
}

#[test]
fn two_half_widths_fit_and_focus_reveals_the_third() {
    let mut ws = Workspace::default();
    let positions = |ws: &mut Workspace| {
        arrange(ws, AREA, Options::default())
            .into_iter()
            .map(|s| s.frame((s.width, s.height)).map(|f| f.x))
            .collect::<Vec<_>>()
    };
    ws.insert(Id(1));
    ws.insert(Id(2));
    assert_eq!(positions(&mut ws), [Some(-988), Some(-493)]);
    ws.insert(Id(3));
    assert_eq!(positions(&mut ws), [None, Some(-988), Some(-493)]);
    ws.navigate(Left);
    assert_eq!(positions(&mut ws), [None, Some(-988), Some(-493)]);
    ws.navigate(Left);
    assert_eq!(positions(&mut ws), [Some(-988), Some(-493), None]);
}

#[test]
fn column_presets_follow_current_outer_width_and_wrap_at_either_end() {
    let mut ws = Workspace::default();
    ws.insert(Id(1));
    ws.insert(Id(2));
    ws.stack_left();
    ws.set_height(Some(Size::Pixels(1)));
    let options = Options::default();
    let steps = [450, 600, 750, 900, 1000];
    let step = |ws: &mut Workspace, forward| {
        let slots = arrange(ws, AREA, options);
        assert_ne!(slots[0].border, slots[1].border);
        let next = options.width_preset(slots[0], &steps, forward);
        assert_eq!(next, options.width_preset(slots[1], &steps, forward));
        ws.set_width(next);
        next
    };
    for ratio in [600, 750, 900, 1000, 450, 600] {
        assert_eq!(step(&mut ws, true), Some(Size::Ratio(ratio)));
    }
    for ratio in [450, 1000, 900] {
        assert_eq!(step(&mut ws, false), Some(Size::Ratio(ratio)));
    }
    ws.set_width(Some(Size::Pixels(590)));
    assert_eq!(step(&mut ws, true), Some(Size::Ratio(750)));
    ws.set_width(Some(Size::Pixels(590)));
    assert_eq!(step(&mut ws, false), Some(Size::Ratio(600)));
    let tiny = arrange(&mut ws, Rect { width: 1, ..AREA }, options)[0];
    assert_eq!(options.width_preset(tiny, &steps, true), None);
    assert_eq!(options.width_preset(tiny, &[], false), None);
}

#[test]
fn center_clips_partial_neighbors_and_respects_actual_dimensions() {
    let mut ws = Workspace::default();
    for i in 1..=3 {
        ws.insert(Id(i));
    }
    ws.focus(Id(2));
    let options = Options {
        width: Size::Pixels(600),
        center: true,
        ..Options::default()
    };
    let slots = arrange(&mut ws, AREA, options);
    let frame = slots[0].frame((900, 1000)).unwrap();
    assert_eq!(frame.x + frame.clip.x, AREA.x);
    assert_eq!(frame.content_width, 596);
    let small = slots[1].frame((300, 200)).unwrap();
    assert_eq!((small.x, small.y), (-650, 280));
    assert_eq!(
        small.clip,
        Rect {
            x: -2,
            y: -2,
            width: 304,
            height: 204
        }
    );
    let last = slots[2].frame((900, 1000)).unwrap();
    assert_eq!(last.x + last.clip.x + last.clip.width, 0);
    assert!(slots[1].frame((0, 1)).is_none());
}

#[test]
fn stacks_remember_focus_and_share_remainder_without_drift() {
    let mut ws = Workspace::default();
    ws.insert(Id(1));
    ws.insert(Id(2));
    assert!(ws.stack_left());
    assert!(ws.shift(Up));
    ws.insert(Id(3));
    ws.navigate(Left);
    assert_eq!(ws.focused(), Some(Id(2)));
    let slots = arrange(
        &mut ws,
        Rect {
            height: 721,
            ..AREA
        },
        Options::default(),
    );
    assert_eq!((slots[0].height, slots[1].height), (342, 341));
    assert!(ws.navigate(Down));
    assert!(ws.split_right());
    assert_eq!(ws.windows().collect::<Vec<_>>(), [Id(2), Id(1), Id(3)]);
    assert_eq!(ws.focused(), Some(Id(1)));
}

#[test]
fn joining_and_leaving_a_stack_works_on_either_side_and_keeps_focus() {
    let mut ws = Workspace::default();
    assert!(!ws.stack_or_split(Right));
    for id in 1..=4 {
        ws.insert(Id(id));
    }
    assert!(!ws.stack_or_split(Right));
    assert!(ws.stack_left());
    assert!(ws.navigate(Up));
    assert!(ws.navigate(Left));
    assert_eq!(ws.focused(), Some(Id(2)));
    assert!(ws.stack_or_split(Right));
    assert_eq!(ws.focused(), Some(Id(2)));
    assert_eq!(
        ws.windows().collect::<Vec<_>>(),
        [Id(1), Id(3), Id(2), Id(4)]
    );
    assert!(!ws.stack_or_split(Up));
    assert!(ws.stack_or_split(Left));
    assert_eq!(ws.focused(), Some(Id(2)));
    assert_eq!(
        ws.windows().collect::<Vec<_>>(),
        [Id(1), Id(2), Id(3), Id(4)]
    );
    assert!(!ws.navigate(Down));
    assert!(ws.stack_or_split(Left));
    assert_eq!(ws.focused(), Some(Id(2)));
    assert!(ws.stack_or_split(Right));
    assert_eq!(ws.focused(), Some(Id(2)));
    assert!(!ws.navigate(Up));
    assert!(ws.navigate(Left));
    assert!(!ws.stack_or_split(Left));
    assert_eq!(ws.focused(), Some(Id(1)));
}

#[test]
fn wide_virtual_coordinates_never_wrap_or_leak() {
    let mut ws = Workspace::default();
    for id in 0..10 {
        ws.insert(Id(id));
    }
    let area = Rect {
        x: 0,
        y: 0,
        width: i32::MAX,
        height: i32::MAX,
    };
    let o = Options {
        width: Size::Pixels(i32::MAX),
        gap: i32::MAX,
        margin: 0,
        ..Options::default()
    };
    let slots = arrange(&mut ws, area, o);
    assert!(
        slots[..9]
            .iter()
            .all(|s| s.frame((s.width, s.height)).is_none())
    );
    assert!(slots[9].frame((i32::MAX, i32::MAX)).is_some());
}

#[test]
fn generated_transitions_preserve_membership_focus_and_geometry() {
    for seed in 1u64..=32 {
        let mut state = seed;
        let mut ws = Workspace::default();
        let mut expected = BTreeSet::new();
        let mut slots = Vec::new();
        let mut repeat = Vec::new();
        for step in 0..1000 {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
            let id = Id((state >> 32) % 32);
            let dir = [Left, Right, Up, Down][(state >> 52) as usize % 4];
            match state >> 60 {
                0..=3 => assert_eq!(ws.insert(id), expected.insert(id)),
                4..=6 => assert_eq!(ws.remove(id), expected.remove(&id)),
                7 => {
                    ws.focus(id);
                }
                8 => {
                    ws.stack_left();
                }
                9 => {
                    ws.split_right();
                }
                10 => {
                    ws.set_width(Some(Size::Pixels(state as i32)));
                }
                11 => {
                    ws.stack_or_split(dir);
                }
                12 => {
                    ws.shift(dir);
                }
                _ => {
                    ws.navigate(dir);
                }
            }
            let area = Rect {
                width: 1 + (state % 1291) as i32,
                height: 1 + ((state >> 32) % 81) as i32,
                ..AREA
            };
            let options = Options {
                center: state & 4 != 0,
                ..Options::default()
            };
            slots.clear();
            repeat.clear();
            ws.arrange(area, options, |s| slots.push(s));
            ws.arrange(area, options, |s| repeat.push(s));
            assert_eq!(slots, repeat, "seed {seed} step {step}");
            assert_eq!(slots.len(), expected.len());
            assert_eq!(ws.windows().collect::<BTreeSet<_>>(), expected);
            assert_eq!(ws.focused().is_none(), expected.is_empty());
            let mut visible_focus = false;
            for s in &slots {
                assert!(s.width > 0 && s.height > 0);
                if let Some(f) = s.frame((s.width, s.height)) {
                    visible_focus |= Some(s.id) == ws.focused();
                    let c = f.clip;
                    assert!(c.width > 0 && c.height > 0);
                    assert!(f.x + c.x >= area.x && f.x + c.x + c.width <= area.x + area.width);
                    assert!(f.y + c.y >= area.y && f.y + c.y + c.height <= area.y + area.height);
                }
            }
            assert_eq!(
                visible_focus,
                !expected.is_empty(),
                "seed {seed} step {step}"
            );
        }
    }
}

#[test]
fn preferred_rows_share_shortage_and_return_to_auto() {
    let mut ws = Workspace::default();
    for i in 1..=3 {
        ws.insert(Id(i));
        if i > 1 {
            ws.stack_left();
        }
    }
    let options = Options {
        margin: 0,
        gap: 0,
        border: 0,
        ..Options::default()
    };
    let heights = |ws: &mut Workspace| {
        arrange(ws, AREA, options)
            .iter()
            .map(|s| s.height)
            .collect::<Vec<_>>()
    };
    ws.set_height(Some(Size::Pixels(120)));
    assert_eq!(heights(&mut ws), [300, 300, 120]);
    ws.focus(Id(2));
    ws.set_height(Some(Size::Ratio(500)));
    assert_eq!(heights(&mut ws), [240, 360, 120]);
    ws.focus(Id(1));
    ws.set_height(Some(Size::Pixels(720)));
    let shrunk = heights(&mut ws);
    assert_eq!(shrunk.iter().sum::<i32>(), 720);
    assert!(shrunk[0] > shrunk[1] && shrunk[1] > shrunk[2] && shrunk[2] > 0);
    ws.set_height(None);
    assert_eq!(heights(&mut ws), [240, 360, 120]);
}
