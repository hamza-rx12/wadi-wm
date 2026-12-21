//! One management batch per event, followed by one presentation. No wall clock
//! or animation. The last tick only presents the previously arranged slots.
use wadi::{
    desktop::{Desktop, OutputId},
    layout::{Direction, Frame, Options, Rect, Size, Slot, WindowId},
};

const OUTPUT: OutputId = OutputId(1);
const AREA: Rect = Rect {
    x: 100,
    y: 40,
    width: 1000,
    height: 720,
};
const OPTIONS: Options = Options {
    gap: 10,
    margin: 10,
    border: 2,
    width: Size::Pixels(600),
    center: true,
};

enum Event {
    Open(u64),
    Left,
    Select(u32),
    Close(u64),
    Redraw,
}

// (ID, local outer x, visible clip x and width relative to content).
// A centered tile starts at 200. Its neighbors are 610 px apart.
type Target = (u64, i32, Option<(i32, i32)>);
const FIRST: Target = (1, 200, Some((-2, 600)));
const PAIR: &[Target] = &[(1, -410, Some((408, 190))), (2, 200, Some((-2, 600)))];
const THIRD: &[Target] = &[
    (1, -1020, None),
    (2, -410, Some((408, 190))),
    (3, 200, Some((-2, 600))),
];
const MIDDLE: &[Target] = &[
    (1, -410, Some((408, 190))),
    (2, 200, Some((-2, 600))),
    (3, 810, Some((-2, 190))),
];
const SURVIVORS: &[Target] = &[(1, -410, Some((408, 190))), (3, 200, Some((-2, 600)))];

#[test]
fn scrolling_replay() {
    use Event::*;
    let steps = [
        (Open(1), &[1][..], Some(1), &[FIRST][..]),
        (Open(2), &[1, 2], Some(2), PAIR),
        (Open(3), &[1, 2, 3], Some(3), THIRD),
        (Left, &[1, 2, 3], Some(2), MIDDLE),
        (Select(2), &[1, 2, 3], None, &[]),
        (Select(1), &[1, 2, 3], Some(2), MIDDLE),
        (Close(2), &[1, 3], Some(3), SURVIVORS),
        (Redraw, &[1, 3], Some(3), SURVIVORS),
    ];
    for _ in 0..2 {
        let mut desktop = Desktop::default();
        desktop.connect(OUTPUT);
        let mut slots = Vec::<Slot>::new();
        for (tick, (event, live, focus, targets)) in steps.iter().enumerate() {
            let at = tick * 16;
            let changed = match *event {
                Open(id) => desktop.insert(WindowId(id)),
                Left => desktop.navigate(Direction::Left),
                Select(number) => {
                    let switched = desktop.select(number, false);
                    assert_eq!(desktop.number(), number, "workspace at {at} ms");
                    switched
                }
                Close(id) => desktop.close(WindowId(id), None),
                Redraw => false,
            };
            if !matches!(event, Redraw) {
                assert!(changed, "event at {at} ms");
                slots.clear();
                desktop.arrange(OUTPUT, AREA, OPTIONS, |slot| slots.push(slot));
            }

            let mut ids: Vec<_> = desktop.windows().map(|id| id.0).collect();
            ids.sort_unstable();
            assert_eq!(desktop.active_output(), Some(OUTPUT), "output at {at} ms");
            assert_eq!(ids, *live, "live at {at} ms");
            assert_eq!(desktop.focused(), focus.map(WindowId), "focus at {at} ms");
            assert_eq!(slots.len(), targets.len(), "slot count at {at} ms");
            // Slot emission order is observable here. River owns node stacking.
            for (slot, &(id, x, clip)) in slots.iter().zip(*targets) {
                assert_eq!(slot.id, WindowId(id), "slot order at {at} ms");
                assert!(!slot.floating);
                assert_eq!((slot.width, slot.height, slot.border), (596, 696, 2));
                let outer = Rect {
                    x,
                    y: 10,
                    width: 600,
                    height: 700,
                };
                assert_eq!(slot.local_rect(), Some(outer), "target {id} at {at} ms");
                let expected = clip.map(|(left, width)| Frame {
                    x: 102 + x,
                    y: 52,
                    clip: Rect {
                        x: left,
                        y: -2,
                        width,
                        height: 700,
                    },
                    content_width: 596,
                    content_height: 696,
                });
                assert_eq!(slot.frame((596, 696)), expected, "frame {id} at {at} ms");
            }
        }
    }
}
