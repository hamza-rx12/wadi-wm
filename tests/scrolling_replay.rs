//! One management batch per event, followed by one presentation. No wall clock
//! or animation. The last tick only presents the previously arranged slots.
use wadi::{
    desktop::{Command, Scrolling, Settings},
    layout::Options,
};
use wadi_engine::{
    Change, Direction, Engine, Event as Input, Frame, Output, OutputId, Rect, Size, Target, Window,
    WindowId,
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
type Expected = (u64, i32, Option<(i32, i32)>);
const FIRST: Expected = (1, 200, Some((-2, 600)));
const PAIR: &[Expected] = &[(1, -410, Some((408, 190))), (2, 200, Some((-2, 600)))];
const THIRD: &[Expected] = &[
    (1, -1020, None),
    (2, -410, Some((408, 190))),
    (3, 200, Some((-2, 600))),
];
const MIDDLE: &[Expected] = &[
    (1, -410, Some((408, 190))),
    (2, 200, Some((-2, 600))),
    (3, 810, Some((-2, 190))),
];
const SURVIVORS: &[Expected] = &[(1, -410, Some((408, 190))), (3, 200, Some((-2, 600)))];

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
        let mut engine = Engine::new(
            Scrolling::default(),
            Settings {
                layout: OPTIONS,
                ..Settings::default()
            },
        );
        engine
            .push(Input::Change(Change::Connect(Output {
                id: OUTPUT,
                area: AREA,
                usable: Some(AREA),
            })))
            .unwrap();
        for (tick, (event, live, focus, targets)) in steps.iter().enumerate() {
            let at = tick * 16;
            let input = match *event {
                Open(id) => Some(Input::Change(Change::Open(Window::new(WindowId(id))))),
                Left => Some(Input::Navigate(Direction::Left)),
                Select(number) => Some(Input::Command(Command::Workspace {
                    number,
                    carry: false,
                })),
                Close(id) => Some(Input::Change(Change::Close(WindowId(id)))),
                Redraw => None,
            };
            let batch = engine.dispatch(input).unwrap();
            let ids: Vec<_> = batch.targets().iter().map(|t| t.id().0).collect();
            assert_eq!(batch.active(), Some(OUTPUT), "output at {at} ms");
            let stack: &[u64] = match tick {
                3..=5 => &[1, 3, 2],
                _ => live,
            };
            assert!(
                batch
                    .stack()
                    .iter()
                    .map(|id| id.0)
                    .eq(stack.iter().copied()),
                "stack at {at} ms"
            );
            let slots: Vec<_> = batch
                .targets()
                .iter()
                .filter_map(|t| match *t {
                    Target::Hidden(_) | Target::Minimized(_) => None,
                    Target::Placed(output, slot) => {
                        assert_eq!(output, OUTPUT);
                        Some(slot)
                    }
                })
                .collect();
            assert_eq!(ids, *live, "live at {at} ms");
            assert_eq!(batch.focus(), focus.map(WindowId), "focus at {at} ms");
            assert_eq!(slots.len(), targets.len(), "slot count at {at} ms");
            for (slot, &(id, x, clip)) in slots.iter().zip(*targets) {
                assert_eq!(slot.id, WindowId(id), "slot order at {at} ms");
                assert!(!slot.raised);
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
            assert!(
                engine
                    .live()
                    .windows()
                    .iter()
                    .map(|w| w.id.0)
                    .eq(live.iter().copied())
            );
            if let Select(number) = event {
                let mut groups = engine.accepted().groups().iter();
                assert!(groups.any(|g| g.shown && g.number == *number));
            }
        }
    }
}
