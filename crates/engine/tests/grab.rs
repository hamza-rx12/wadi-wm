//! The mouse holds a window only as long as the WM and the engine agree.
use wadi_engine::*;

const AREA: Rect = Rect {
    x: 0,
    y: 0,
    width: 800,
    height: 600,
};

/// Every window fills the display, and the chosen one has the focus. It accepts
/// every grab in every decision, and never asks for a new one itself.
struct Eager {
    chosen: Option<WindowId>,
    dragged: usize,
    accepts: bool,
    decided: usize,
}

impl Wm for Eager {
    type Command = bool;
    type Placement = ();
    type Settings = ();

    fn initialize(&mut self, _: &Live, _: &Past, _: &()) -> Result<(), &'static str> {
        Ok(())
    }

    fn update(&mut self, _: Now<()>, event: Event<bool>) -> Result<bool, &'static str> {
        match event {
            Event::Command(accepts) => self.accepts = accepts,
            Event::Drag { .. } => self.dragged += 1,
            Event::Focus(id) => self.chosen = Some(id),
            Event::Change(Change::Open(w)) => self.chosen = Some(w.id),
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn decide(&mut self, now: Now<()>, out: &mut Decision) -> Result<(), &'static str> {
        self.decided += 1;
        for o in now.live.outputs() {
            out.active = Some(o.id);
            for w in now.live.windows() {
                let slot = Slot::new(w.id, AREA, AREA, 0, false).ok_or("no room")?;
                out.target(Target::Placed(o.id, slot));
            }
            out.focus = self.chosen.filter(|id| now.live.window(*id).is_some());
        }
        out.hide_rest = true;
        out.grab = self.accepts;
        Ok(())
    }
}

const ONE: WindowId = WindowId(1);
const TWO: WindowId = WindowId(2);

fn two() -> Engine<Eager> {
    let wm = Eager {
        chosen: None,
        dragged: 0,
        accepts: true,
        decided: 0,
    };
    let mut engine = Engine::new(wm, ());
    let output = Output {
        id: OutputId(1),
        area: AREA,
        usable: Some(AREA),
    };
    engine
        .dispatch([
            Event::Change(Change::Connect(output)),
            Event::Change(Change::Open(Window::new(ONE))),
            Event::Change(Change::Open(Window::new(TWO))),
        ])
        .unwrap();
    engine
}

fn begin(id: WindowId) -> Event<bool> {
    Event::BeginDrag {
        sample: Slot::new(id, AREA, AREA, 0, false).unwrap(),
        moving: false,
        kind: DragKind::Move,
        grip: (0, 0),
    }
}

#[test]
fn the_answer_to_a_grab_is_always_a_new_decision() {
    let mut engine = two();
    // Without a mouse, the answer means nothing.
    assert_eq!(engine.accepted().grab(), None);
    let before = engine.wm().decided;
    assert_eq!(engine.dispatch([begin(TWO)]).unwrap().grab(), Some(TWO));
    assert_eq!(engine.wm().decided, before + 1);
    // The end needs no answer.
    let end = engine.dispatch([Event::EndDrag(TWO)]).unwrap();
    assert_eq!((end.grab(), end.focus()), (None, Some(TWO)));
    assert_eq!(engine.wm().decided, before + 1);

    engine.dispatch([Event::Command(false)]).unwrap();
    assert_eq!(engine.dispatch([begin(TWO)]).unwrap().grab(), None);
    assert_eq!(engine.wm().decided, before + 3);
}

#[test]
fn a_grab_that_ended_does_not_come_back() {
    for (lose, regain) in [
        (Event::Focus(ONE), Event::Focus(TWO)),
        (Event::Command(false), Event::Command(true)),
    ] {
        let mut engine = two();
        engine.dispatch([begin(TWO)]).unwrap();
        assert_eq!(engine.dispatch([lose]).unwrap().grab(), None);
        let back = engine.dispatch([regain]).unwrap();
        assert_eq!((back.focus(), back.grab()), (Some(TWO), None));
        // The next one is a new one.
        assert_eq!(engine.dispatch([begin(TWO)]).unwrap().grab(), Some(TWO));
    }
}

#[test]
fn a_mouse_that_moves_on_after_its_grab_moves_nothing() {
    let drag = Event::Drag {
        id: TWO,
        delta: (9, 9),
    };
    let mut engine = two();
    engine.dispatch([drag]).unwrap();
    assert_eq!(engine.wm().dragged, 0);
    engine.dispatch([begin(TWO), drag]).unwrap();
    engine.dispatch([drag]).unwrap();
    assert_eq!(engine.wm().dragged, 2);
    engine.dispatch([Event::Focus(ONE)]).unwrap();
    engine.dispatch([drag]).unwrap();
    engine.dispatch([Event::EndDrag(TWO), drag]).unwrap();
    assert_eq!(engine.wm().dragged, 2);
}

#[test]
fn one_mouse_holds_one_window() {
    let mut engine = two();
    // This window does not have the focus.
    assert_eq!(engine.dispatch([begin(ONE)]).unwrap().grab(), None);
    engine.dispatch([begin(TWO)]).unwrap();
    assert!(!engine.push(begin(ONE)).unwrap());
    assert!(!engine.push(begin(WindowId(9))).unwrap());
    // The end of another one changes nothing.
    let held = engine.dispatch([Event::EndDrag(ONE)]).unwrap();
    assert_eq!(held.grab(), Some(TWO));
    engine.push(Event::Change(Change::Close(TWO))).unwrap();
    assert_eq!(engine.accepted().grab(), None, "before any decision");
    let left = engine.dispatch([Event::Focus(ONE), begin(ONE)]).unwrap();
    assert_eq!(left.grab(), Some(ONE));
}

#[test]
fn a_grab_goes_when_its_window_loses_the_focus_or_its_display() {
    for change in [
        Change::Update(Window {
            focusable: false,
            ..Window::new(TWO)
        }),
        Change::Disconnect(OutputId(1)),
    ] {
        let mut engine = two();
        engine.dispatch([begin(TWO)]).unwrap();
        engine.push(Event::Change(change)).unwrap();
        assert_eq!(engine.accepted().grab(), None, "{change:?}");
    }
}
