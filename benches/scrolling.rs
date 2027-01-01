//! One focus move and one arrangement per step. No frame calculation.
use std::{hint::black_box, iter::repeat_n, time::Instant};
use wadi::{
    desktop::{Desktop, Scrolling, Settings},
    layout::Options,
    managers::{self, Running},
};
use wadi_engine::{
    Change, Direction, Engine, Event, Output, OutputId, Rect, Size, Slot, Target, Window, WindowId,
    descriptor::Value,
};

const OUTPUT: OutputId = OutputId(1);
const AREA: Rect = Rect {
    x: 0,
    y: 0,
    width: 1920,
    height: 1080,
};
const OPTIONS: Options = Options {
    gap: 10,
    margin: 10,
    border: 2,
    width: Size::Ratio(500),
    center: false,
};

fn step(
    desktop: &mut Desktop,
    area: Rect,
    direction: Direction,
    emit: impl FnMut(Slot),
) -> Option<WindowId> {
    desktop.navigate(direction);
    desktop.arrange(OUTPUT, area, OPTIONS, emit);
    desktop.focused()
}

fn sweep(count: usize) -> impl Iterator<Item = Direction> + Clone {
    repeat_n(Direction::Left, count - 1).chain(repeat_n(Direction::Right, count - 1))
}

// Start at the right edge. Two equal columns and a 10 px gap fill the
// viewport. Verify a full round trip before timing the same input stream.
fn verify(
    area: Rect,
    count: usize,
    mut advance: impl FnMut(Direction, &mut dyn FnMut(Slot)) -> Option<WindowId>,
) {
    let width = (area.width - 30) / 2;
    let mut selected = count - 1;
    for direction in sweep(count) {
        let left = if direction == Direction::Left {
            selected -= 1;
            selected
        } else {
            selected += 1;
            selected - 1
        };
        let mut seen = 0;
        let focus = advance(direction, &mut |slot| {
            assert_eq!(slot.id, WindowId(seen as u64 + 1));
            let rect = slot.local_rect().unwrap();
            assert_eq!(rect.x, 10 + (seen as i32 - left as i32) * (width + 10));
            assert_eq!(
                (rect.y, rect.width, rect.height),
                (10, width, area.height - 20)
            );
            seen += 1;
        });
        assert_eq!(seen, count);
        assert_eq!(focus, Some(WindowId(selected as u64 + 1)));
    }
}

fn main() {
    let scale = match std::env::var("WADI_BENCH_SCALE").as_deref() {
        Ok("1") | Err(std::env::VarError::NotPresent) => 1,
        Ok("4") => 4,
        _ => {
            eprintln!("WADI_BENCH_SCALE must be 1 or 4");
            std::process::exit(2);
        }
    };
    let engine = std::env::var_os("WADI_BENCH_ENGINE").is_some();
    // As the compositor runs it, behind one indirect call per event.
    let listed = std::env::var_os("WADI_BENCH_LISTED").is_some();
    let (area, counts): (Rect, &[usize]) = if std::env::var_os("WADI_BENCH_PAIR").is_some() {
        (
            Rect {
                width: 1280,
                height: 720,
                ..AREA
            },
            &[2],
        )
    } else {
        (AREA, &[8, 64, 512, 2048])
    };
    for &count in counts {
        let facts = |push: &mut dyn FnMut(Change)| {
            push(Change::Connect(Output {
                id: OUTPUT,
                area,
                usable: Some(area),
            }));
            for id in 1..=count {
                push(Change::Open(Window::new(WindowId(id as u64))));
            }
        };
        if listed {
            let options = [
                ("gaps".into(), Value::Integer(OPTIONS.gap.into())),
                ("margin".into(), Value::Integer(OPTIONS.margin.into())),
            ];
            let wm = managers::standard().choose(&options, OPTIONS.border);
            let mut wm = black_box(wm.unwrap().start());
            facts(&mut |change| {
                wm.push(Event::Change(change)).unwrap();
            });
            wm.finish().unwrap();
            verify(area, count, |direction, emit| {
                listed_step(&mut *wm, direction, emit)
            });
            measure(count, scale, |direction| {
                black_box(listed_step(&mut *wm, direction, consume));
            });
        } else if engine {
            let mut wm = Engine::new(
                Scrolling::default(),
                Settings {
                    layout: OPTIONS,
                    ..Settings::default()
                },
            );
            facts(&mut |change| {
                wm.push(Event::Change(change)).unwrap();
            });
            wm.finish().unwrap();
            verify(area, count, |direction, emit| {
                engine_step(&mut wm, direction, emit)
            });
            measure(count, scale, |direction| {
                black_box(engine_step(&mut wm, direction, consume));
            });
        } else {
            let mut desktop = Desktop::default();
            desktop.connect(OUTPUT);
            for id in 1..=count {
                desktop.insert(WindowId(id as u64));
            }
            desktop.arrange(OUTPUT, area, OPTIONS, |_| {});
            verify(area, count, |direction, emit| {
                step(&mut desktop, area, direction, emit)
            });
            measure(count, scale, |direction| {
                black_box(step(&mut desktop, area, direction, consume));
            });
        }
    }
}

fn consume(slot: Slot) {
    black_box(slot);
}

fn engine_step(
    wm: &mut Engine<Scrolling>,
    direction: Direction,
    mut emit: impl FnMut(Slot),
) -> Option<WindowId> {
    let batch = wm.dispatch([Event::Navigate(direction)]).unwrap();
    for &target in batch.targets() {
        let Target::Placed(OUTPUT, slot) = target else {
            panic!("unexpected target")
        };
        emit(slot);
    }
    batch.focus()
}

fn listed_step(
    wm: &mut dyn Running,
    direction: Direction,
    mut emit: impl FnMut(Slot),
) -> Option<WindowId> {
    wm.push(Event::Navigate(direction)).unwrap();
    let batch = wm.finish().unwrap();
    for &target in batch.targets() {
        let Target::Placed(OUTPUT, slot) = target else {
            panic!("unexpected target")
        };
        emit(slot);
    }
    batch.focus()
}

fn measure(count: usize, scale: usize, mut advance: impl FnMut(Direction)) {
    let steps = scale * 1_048_576 / count;
    let mut directions = sweep(count).cycle();
    let mut samples = [0.0; 10];
    for sample in &mut samples {
        let start = Instant::now();
        for direction in directions.by_ref().take(steps) {
            advance(black_box(direction));
        }
        *sample = start.elapsed().as_secs_f64() * 1e9 / steps as f64;
    }
    let measured = &mut samples[1..];
    measured.sort_by(f64::total_cmp);
    println!(
        "{count} columns, {steps} steps per batch: median {:.0} ns/step (range {:.0}..{:.0})",
        measured[4], measured[0], measured[8]
    );
}
