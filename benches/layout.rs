//! A complete focus step, including presentation geometry, without Wayland.
use std::{hint::black_box, time::Instant};
use wadi::layout::{Direction, Options, Rect, WindowId, Workspace};

fn main() {
    let area = Rect {
        x: 0,
        y: 0,
        width: 1920,
        height: 1080,
    };
    for count in [8u64, 64, 512, 2048] {
        let mut ws = Workspace::default();
        for n in 0..count {
            ws.insert(WindowId(n));
        }
        let mut direction = Direction::Left;
        let steps = 1_048_576 / count;
        let mut samples = [0.0; 10];
        for sample in &mut samples {
            let start = Instant::now();
            for _ in 0..steps {
                if !ws.navigate(direction) {
                    direction = if direction == Direction::Left {
                        Direction::Right
                    } else {
                        Direction::Left
                    };
                    ws.navigate(direction);
                }
                ws.arrange(black_box(area), black_box(Options::default()), |slot| {
                    black_box(slot.frame((slot.width, slot.height)));
                });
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
