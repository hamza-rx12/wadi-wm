#[path = "../examples/floating_rust/mod.rs"]
mod floating_rust;
#[path = "../examples/local/mod.rs"]
mod local;

use floating_rust::{Command::MoveBy, Floating};
use local::{Active, Prepared};
use wadi::{
    desktop::{Command as Scroll, OutputId, Scrolling},
    layout::{Direction, Rect, WindowId as W},
    wm::{
        Candidate, Change, Engine, Error, Event, Invalid, Live, Output, Policy, Proposal, Target,
        View, Window,
        descriptor::{Binding, Definition, Source::*, Value},
    },
};

fn connect<C, P>() -> Event<C, P> {
    let area = Rect {
        x: 0,
        y: 0,
        width: 1200,
        height: 700,
    };
    Event::Change(Change::Connect(Output {
        id: OutputId(1),
        area,
        usable: Some(area),
    }))
}

fn open<C, P>(id: u64) -> Event<C, P> {
    Event::Change(Change::Open(Window::new(W(id))))
}
fn close<C, P>(id: u64) -> Event<C, P> {
    Event::Change(Change::Close(W(id)))
}
fn key<C, P>(binding: Binding<C>) -> Event<C, P> {
    match binding {
        Binding::Navigate(dir) => Event::Navigate(dir),
        Binding::Command(command) => Event::Command(command),
    }
}

#[test]
fn replace_both_ways_at_the_live_boundary() {
    let mut native = Engine::<Scrolling>::default();
    native
        .dispatch([
            connect(),
            open(1),
            open(2),
            Event::Command(Scroll::Workspace {
                number: 2,
                carry: false,
            }),
            open(3),
            open(4),
        ])
        .unwrap();
    let mut active = Active::Scrolling(native, Default::default());
    let native_keys = [('h', "focus_left", Explicit)];
    Prepared::new("scrolling", &[], &native_keys, 2)
        .unwrap()
        .commit(&mut active)
        .unwrap();

    Prepared::new(
        "scrolling",
        &[("margin".into(), Value::Integer(40))],
        &native_keys,
        2,
    )
    .unwrap()
    .commit(&mut active)
    .unwrap();
    let float_keys = [
        ('h', "move_right", Explicit),
        ('s', "stack_left", Inherited),
    ];
    let plan = Prepared::new("floating_rust", &[], &float_keys, 2).unwrap();
    let Active::Scrolling(old, keys) = &mut active else {
        panic!()
    };
    assert_eq!(old.policy().workspace(), 2);
    assert_eq!(old.settings().layout.margin, 40);
    assert_eq!(old.decisions().target(W(1)), Some(Target::Hidden(W(1))));
    old.dispatch([close(4), open(5), key(keys[&'h'])]).unwrap();
    assert_eq!(old.decisions().focus(), Some(W(3)));
    plan.commit(&mut active).unwrap();
    let Active::Floating(wm, keys) = &mut active else {
        panic!()
    };
    assert_eq!(wm.decisions().stack(), [W(1), W(2), W(5), W(3)]);
    assert_eq!(wm.decisions().focus(), Some(W(3)));
    assert_eq!(keys.len(), 1);
    assert!(
        wm.decisions()
            .targets()
            .iter()
            .all(|t| matches!(t,Target::Placed(_,slot) if slot.floating))
    );
    let x = |wm: &Engine<Floating>| {
        let Some(Target::Placed(_, slot)) = wm.decisions().target(W(3)) else {
            panic!()
        };
        slot.local_rect().unwrap().x
    };
    assert_eq!(x(wm), 120);
    let before = wm.decisions().clone();
    for invalid in [
        Prepared::new("unknown", &[], &float_keys, 2),
        Prepared::new(
            "floating_rust",
            &[("snap_distnace".into(), Value::Integer(0))],
            &float_keys,
            2,
        ),
        Prepared::new(
            "floating_rust",
            &[("snap_distance".into(), Value::Integer(-1))],
            &float_keys,
            2,
        ),
        Prepared::new("floating_rust", &[], &[('h', "stack_left", Explicit)], 2),
        Prepared::new(
            "floating_rust",
            &[],
            &[('h', "focus_left", Explicit), ('h', "move_right", Explicit)],
            2,
        ),
    ] {
        assert!(invalid.is_err());
        assert_eq!(*wm.decisions(), before);
    }
    assert!(Definition::<()>::new("bad", 2, vec![], vec![]).is_err());
    wm.dispatch([key(keys[&'h'])]).unwrap();
    assert_eq!(x(wm), 152);
    wm.dispatch([Event::Command(MoveBy(-140, 0))]).unwrap();
    assert_eq!(x(wm), 0); // Requested x=12 snaps to the edge.
    let pointer = wm.decisions().targets().as_ptr();
    let left = [('h', "move_left", Explicit)];
    Prepared::new("floating_rust", &[], &left, 2)
        .unwrap()
        .commit(&mut active)
        .unwrap();
    let Active::Floating(wm, keys) = &active else {
        panic!()
    };
    assert_eq!(pointer, wm.decisions().targets().as_ptr());
    assert_eq!(keys[&'h'], Binding::Command(MoveBy(-32, 0)));
    Prepared::new(
        "floating_rust",
        &[("snap_distance".into(), Value::Integer(0))],
        &left,
        2,
    )
    .unwrap()
    .commit(&mut active)
    .unwrap();
    let Active::Floating(wm, keys) = &mut active else {
        panic!()
    };
    assert_eq!(x(wm), 12);
    assert_eq!(wm.decisions().focus(), Some(W(3)));
    let plan = Prepared::new("scrolling", &[], &native_keys, 2).unwrap();
    wm.dispatch([key(keys[&'h']), close(5), open(6), Event::Focus(W(2))])
        .unwrap();
    assert_eq!(x(wm), 0);
    plan.commit(&mut active).unwrap();
    let Active::Scrolling(mut wm, keys) = active else {
        panic!()
    };
    assert_eq!(wm.decisions().focus(), Some(W(2)));
    assert_eq!(wm.policy().workspace(), 1);
    assert_eq!(wm.decisions().target(W(5)), None);
    assert_eq!(wm.decisions().targets().len(), 4);
    wm.dispatch([key(keys[&'h'])]).unwrap();
    assert_eq!(wm.decisions().focus(), Some(W(1)));
    for id in [1, 2, 3, 6] {
        assert_eq!(
            wm.dispatch([Event::Focus(W(id))]).unwrap().focus(),
            Some(W(id))
        );
    }
}

#[derive(Default, Clone)]
struct Trial {
    counter: usize,
}
impl Policy for Trial {
    type Command = ();
    type Placement = ();
    type Settings = bool;
    fn initialize(&mut self, _: &Live, _: &bool) -> Result<(), &'static str> {
        Ok(())
    }
    fn update(&mut self, _: View<'_, bool>, _: Event<()>) -> Result<bool, &'static str> {
        self.counter += 1;
        Ok(true)
    }
    fn propose(&mut self, view: View<'_, bool>, out: &mut Proposal) -> Result<(), &'static str> {
        self.counter += 1;
        out.active = Some(OutputId(1));
        out.focus = Some(W(1));
        let area = view
            .live
            .output(OutputId(1))
            .and_then(|o| o.usable)
            .ok_or("missing output")?;
        for w in view.live.windows() {
            if *view.settings && w.id == W(1) {
                out.target(Target::Hidden(w.id));
            } else {
                let slot = wadi::layout::Slot::new(w.id, area, area, 2, true)
                    .ok_or("invalid test area")?;
                out.target(Target::Placed(OutputId(1), slot));
            }
        }
        Ok(())
    }
}

#[test]
fn trial_failure_leaves_active_state_and_keys_untouched() {
    let mut wm = Engine::<Scrolling>::default();
    wm.dispatch([connect(), open(1)]).unwrap();
    let before = wm.decisions().clone();
    let invalid = Candidate::new(true, 'z');
    assert!(matches!(
        invalid.switch(&wm, Trial::default()),
        Err(Error::Invalid(Invalid::Focus(W(1))))
    ));
    assert_eq!(wm.decisions(), &before);
    wm.push(open(2)).unwrap();
    assert!(matches!(
        Candidate::new(false, 'x').switch(&wm, Trial::default()),
        Err(Error::Pending)
    ));
    wm.finish().unwrap();
    let (mut trial, mut binding) = Candidate::new(false, Direction::Right)
        .switch(&wm, Trial::default())
        .unwrap();
    let count = trial.policy().counter;
    let before = trial.decisions().clone();
    assert_eq!(before.focus(), Some(W(1)));
    assert!(matches!(before.target(W(1)), Some(Target::Placed(..))));
    let invalid = Candidate::new(true, Direction::Left);
    assert_eq!(
        invalid.apply(&mut trial, &mut binding),
        Err(Error::Invalid(Invalid::Focus(W(1))))
    );
    assert_eq!(trial.decisions(), &before);
    assert_eq!(trial.policy().counter, count);
    assert!(!trial.failed());
    assert!(!trial.settings());
    assert_eq!(binding, Direction::Right);
    trial.dispatch([Event::Navigate(binding)]).unwrap();
    assert_eq!(trial.policy().counter, count + 2);
    let mut fresh = trial.into_recovery(Default::default());
    assert_eq!(fresh.finish().unwrap().targets().len(), 2);
}
