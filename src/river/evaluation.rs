//! Exercise the production action queue and adapter without a compositor.
//! Keep this in the binary's tests so no host internals become library API.
use super::*;
use crate::{active::Active, config::LUA_ENTRIES, input::Key};
use std::hint::black_box;
use wadi_engine::{
    Decisions,
    Direction::{Left, Right},
    Target,
};

const AREA: Rect = Rect {
    x: 0,
    y: 0,
    width: 1920,
    height: 1080,
};
const SCREEN: OutputId = OutputId(1);
const PATH: [Action; 4] = [
    Action::Navigate(Left),
    Action::Navigate(Left),
    Action::Navigate(Right),
    Action::Navigate(Right),
];

fn session(name: &str) -> State {
    let mut config = match name {
        "scrolling" => Config::default(),
        "floating" | "floating_rust" => {
            let file = format!("examples/{}.lua", name.replace('_', "-"));
            Config::load(Some(Path::new(&file))).unwrap()
        }
        _ => panic!("expected scrolling, floating_rust or floating"),
    };
    for (key, index) in [("Super+H", 0), ("Super+L", 2)] {
        assert_eq!(config.keys[&Key::parse(key).unwrap()], PATH[index]);
    }
    let mut state = State {
        engine: Active::new(&mut config),
        config,
        ..State::default()
    };
    state.input(Event::Change(Change::Connect(wadi_engine::Output {
        id: SCREEN,
        area: AREA,
        usable: Some(AREA),
    })));
    for n in 1..=3 {
        state.input(Event::OpenWith(
            wadi_engine::Window::new(WindowId(n)),
            Placement::default(),
        ));
    }
    state.engine.finish().unwrap();
    state
}

fn step(state: &mut State, action: Action) -> &Decisions {
    state.pending.push_back(action);
    state.apply_actions();
    state.engine.finish().unwrap()
}

fn verify(name: &str, state: &mut State) {
    let floating = name != "scrolling";
    assert_eq!(matches!(state.engine, Active::Lua(_)), name == "floating");
    LUA_ENTRIES.set(0);
    let mut updates = 0;
    let mut proposals = 0;
    for (i, action) in PATH.into_iter().enumerate() {
        let focus = [2, 1, 2, 3][i];
        let stack = [[1, 3, 2], [3, 2, 1], [3, 1, 2], [1, 2, 3]][i];
        // An initialized, clean engine must accept one navigation update
        // and publish a fresh complete proposal for every successful move.
        assert!(!state.engine.dirty());
        let previous = state.engine.decisions().targets().as_ptr();
        state.pending.push_back(action);
        state.apply_actions();
        updates += usize::from(state.engine.dirty());
        let d = state.engine.finish().unwrap();
        proposals += usize::from(d.targets().as_ptr() != previous);
        assert_eq!(d.active(), Some(SCREEN));
        assert_eq!(d.focus(), Some(WindowId(focus)));
        assert_eq!(d.stack(), stack.map(WindowId));
        assert_eq!(d.targets().len(), 3);
        for (j, target) in d.targets().iter().enumerate() {
            let Target::Placed(SCREEN, slot) = target else {
                panic!("expected placed target")
            };
            let index = j as i32;
            let expected = if floating {
                let pos = 40 * (index + 1);
                Rect {
                    x: pos,
                    y: pos,
                    width: AREA.width * 6 / 10,
                    height: AREA.height * 7 / 10,
                }
            } else {
                let left = [1, 0, 0, 1][i];
                Rect {
                    x: 10 + (index - left) * 955,
                    y: 10,
                    width: 945,
                    height: 1060,
                }
            };
            assert_eq!(slot.id, WindowId(j as u64 + 1));
            assert_eq!(slot.work_area(), AREA);
            assert_eq!(slot.local_rect(), Some(expected));
            assert_eq!((slot.border, slot.floating), (2, floating));
        }
    }
    assert_eq!((updates, proposals), (4, 4));
    let lua = LUA_ENTRIES.replace(0);
    assert_eq!(lua, if name == "floating" { 8 } else { 0 });
    let previous = state.engine.decisions().targets().as_ptr();
    for _ in 0..256 {
        assert!(!state.engine.dirty());
        let d = state.engine.finish().unwrap();
        assert_eq!(d.targets().as_ptr(), previous);
        for target in d.targets() {
            let Target::Placed(_, slot) = target else {
                panic!()
            };
            black_box(slot.frame((slot.width, slot.height)));
        }
    }
    assert_eq!(LUA_ENTRIES.get(), 0);
    println!(
        "{name} navigation updates={updates} proposals={proposals} Lua={lua}, 256 redraws unchanged Lua=0"
    );
}

#[test]
fn dispatch_contract() {
    for name in ["scrolling", "floating_rust", "floating"] {
        verify(name, &mut session(name));
    }
}

#[test]
#[ignore = "release benchmark, see docs/performance.md"]
fn dispatch_benchmark() {
    let name = std::env::var("WADI_POLICY").unwrap();
    let mut state = session(&name);
    verify(&name, &mut state);
    let scale = match std::env::var("WADI_BENCH_SCALE").as_deref() {
        Err(std::env::VarError::NotPresent) | Ok("1") => 1,
        Ok("4") => 4,
        _ => panic!("expected scale 1 or 4"),
    };
    let steps = scale * 2048;
    let mut samples = [0.; 10];
    for sample in &mut samples {
        let start = Instant::now();
        for _ in 0..steps / PATH.len() {
            for action in PATH {
                let d = step(&mut state, black_box(action));
                black_box((d.focus(), d.active(), d.stack(), d.targets()));
            }
        }
        *sample = start.elapsed().as_secs_f64() * 1e9 / steps as f64;
        assert_eq!(state.engine.decisions().focus(), Some(WindowId(3)));
    }
    let measured = &mut samples[1..];
    measured.sort_by(f64::total_cmp);
    println!(
        "{name} {steps} steps per batch: median {:.0} ns/step (range {:.0}..{:.0})",
        measured[4], measured[0], measured[8]
    );
}
