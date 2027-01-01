//! The list of windows belongs to the engine, so it outlives a WM that fails.
use wadi::desktop::{Placement, Scrolling, Settings};
use wadi_engine::{
    Change::*, Decision, Engine, Error, Event, Event::*, Invalid, Live, Now, Output as Screen,
    OutputId as O, Past, Rect, Slot, Target, Window, WindowId as W, Wm,
};

const AREA: Rect = Rect {
    x: 0,
    y: 0,
    width: 1200,
    height: 700,
};
fn screen(n: u64) -> Screen {
    Screen {
        id: O(n),
        area: AREA,
        usable: Some(AREA),
    }
}

#[derive(Clone, Copy)]
enum Fault {
    Duplicate,
    Stale,
    Geometry,
    Explicit,
}

struct Broken {
    fault: Fault,
    calls: usize,
}
impl Wm for Broken {
    type Settings = ();
    type Command = ();
    type Placement = ();
    fn initialize(&mut self, _: &Live, _: &Past, _: &()) -> Result<(), &'static str> {
        Ok(())
    }
    fn update(&mut self, _: Now<'_, ()>, _: Event<()>) -> Result<bool, &'static str> {
        Ok(true)
    }
    fn decide(&mut self, _: Now<'_, ()>, out: &mut Decision) -> Result<(), &'static str> {
        self.calls += 1;
        out.target(Target::Hidden(W(1)));
        let mut slot = Slot::new(W(2), AREA, AREA, 2, false).unwrap();
        match self.fault {
            Fault::Duplicate => out.target(Target::Hidden(W(1))),
            Fault::Stale => out.target(Target::Hidden(W(99))),
            Fault::Geometry => {
                slot.width = 0;
                out.target(Target::Placed(O(1), slot));
            }
            Fault::Explicit => return Err("explicit failure"),
        }
        Ok(())
    }
}

/// Another WM for the same windows, which knows nothing of the last one.
fn fresh<P: Wm>(engine: Engine<P>) -> Engine<Scrolling> {
    let inventory = engine.into_inventory();
    Engine::from_inventory(Scrolling::default(), Settings::default(), inventory)
}

fn assert_reachable(wm: &mut Engine<Scrolling>, ids: &[W]) {
    assert_eq!(wm.live().windows().len(), ids.len());
    let mut stack = wm.accepted().stack().to_vec();
    stack.sort();
    assert_eq!(stack, ids);
    assert_eq!(
        wm.accepted()
            .targets()
            .iter()
            .map(|t| t.id())
            .collect::<Vec<_>>(),
        ids
    );
    for &id in ids {
        let decisions = wm.dispatch([Focus(id)]).unwrap();
        assert_eq!(decisions.focus(), Some(id));
        let Some(Target::Placed(_, s)) = decisions.target(id) else {
            panic!()
        };
        assert!(s.frame((s.width, s.height)).is_some());
    }
}

#[test]
fn quarantine_once_and_rebuild_with_late_changes() {
    for (fault, error) in [
        (Fault::Duplicate, Error::Invalid(Invalid::Duplicate(W(1)))),
        (Fault::Stale, Error::Invalid(Invalid::Window(W(99)))),
        (Fault::Geometry, Error::Invalid(Invalid::Geometry(W(2)))),
        (Fault::Explicit, Error::Policy("explicit failure")),
    ] {
        let mut active = Engine::new(Broken { fault, calls: 0 }, ());
        assert_eq!(
            active.dispatch([
                Change(Connect(screen(1))),
                Change(Open(Window::new(W(1)))),
                Change(Open(Window::new(W(2))))
            ]),
            Err(error)
        );
        assert_eq!(active.finish(), Err(Error::Failed));
        assert_eq!(
            active.dispatch([
                Change(Open(Window::new(W(3)))),
                Change(Close(W(2))),
                Change(Disconnect(O(1)))
            ]),
            Err(Error::Failed)
        );
        assert_eq!(active.wm().calls, 1);
        let mut wm = fresh(active);
        let parked = wm.finish().unwrap();
        assert_eq!(parked.focus(), None);
        assert_eq!(
            parked.targets(),
            [Target::Hidden(W(1)), Target::Hidden(W(3))]
        );
        wm.dispatch([Change(Connect(screen(2)))]).unwrap();
        assert_reachable(&mut wm, &[W(1), W(3)]);
    }
}

#[test]
fn a_fresh_start_reveals_hidden_windows_and_avoids_a_blocked_display() {
    let mut wm = Engine::<Scrolling>::default();
    let mut blocked = screen(1);
    blocked.usable = None;
    let on_three = Placement {
        workspace: Some(3),
        ..Placement::default()
    };
    wm.dispatch([
        Change(Connect(blocked)),
        Change(Connect(screen(2))),
        Change(Open(Window::new(W(1)))),
        OpenWith(Window::new(W(2)), on_three),
        Change(Open(Window::new(W(3)))),
        Focus(W(2)),
    ])
    .unwrap();
    assert_eq!(wm.accepted().target(W(1)), Some(Target::Hidden(W(1))));
    let mut wm = fresh(wm);
    let first = wm.finish().unwrap();
    assert_eq!((first.active(), first.focus()), (Some(O(2)), Some(W(3))));
    assert_reachable(&mut wm, &[W(1), W(2), W(3)]);
    // A change that no decision has answered yet counts as well.
    let mut last = Window::new(W(3));
    last.focusable = false;
    wm.push(Change(Update(last))).unwrap();
    let mut wm = fresh(wm);
    assert_eq!(wm.finish().unwrap().focus(), Some(W(2)));
}

#[test]
fn failed_rebuild_remains_failed_without_retries() {
    let mut wm = fresh(Engine::<Scrolling>::default());
    let invalid = Placement {
        workspace: Some(0),
        ..Placement::default()
    };
    assert!(wm.push(OpenWith(Window::new(W(1)), invalid)).is_err());
    assert_eq!(wm.finish(), Err(Error::Failed));
    assert_eq!(wm.finish(), Err(Error::Failed));
    assert!(wm.live().window(W(1)).is_some());
}
