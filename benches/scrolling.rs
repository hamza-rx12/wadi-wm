//! One focus move and one arrangement per step. No frame calculation.
use std::{hint::black_box, iter::repeat_n, time::Instant};
use wadi::{
    desktop::{Desktop, OutputId},
    layout::{Direction, Options, Rect, Size, Slot, WindowId},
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

fn step(desktop: &mut Desktop, direction: Direction, emit: impl FnMut(Slot)) -> Option<WindowId> {
    desktop.navigate(direction);
    desktop.arrange(OUTPUT, AREA, OPTIONS, emit);
    desktop.focused()
}

fn sweep(count: usize) -> impl Iterator<Item = Direction> + Clone {
    repeat_n(Direction::Left, count - 1).chain(repeat_n(Direction::Right, count - 1))
}

// Start at the right edge. Two 945 px columns and a 10 px gap fill the
// viewport. Verify a full round trip before timing the same input stream.
fn verify(desktop: &mut Desktop, count: usize) {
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
        let focus = step(desktop, direction, |slot| {
            assert_eq!(slot.id, WindowId(seen as u64 + 1));
            let rect = slot.local_rect().unwrap();
            assert_eq!(rect.x, 10 + (seen as i32 - left as i32) * 955);
            assert_eq!((rect.y, rect.width, rect.height), (10, 945, 1060));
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
    for count in [8, 64, 512, 2048] {
        let mut desktop = Desktop::default();
        desktop.connect(OUTPUT);
        for id in 1..=count {
            desktop.insert(WindowId(id as u64));
        }
        desktop.arrange(OUTPUT, AREA, OPTIONS, |_| {});
        verify(&mut desktop, count);

        let steps = scale * 1_048_576 / count;
        let mut directions = sweep(count).cycle();
        let mut samples = [0.0; 10];
        for sample in &mut samples {
            let start = Instant::now();
            for direction in directions.by_ref().take(steps) {
                black_box(step(&mut desktop, black_box(direction), |slot| {
                    black_box(slot);
                }));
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
}
