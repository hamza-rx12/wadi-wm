use wadi::{
    desktop::{Command, OutputId, Scrolling, Settings},
    layout::{Direction, Rect, WindowId},
    wm::{
        Change, Engine, Error, Event, Invalid, Live, Output, Past, Policy, Proposal, Target, View,
        Window,
    },
};

#[derive(Default)]
struct Probe {
    updates: usize,
    proposals: usize,
}
impl Policy for Probe {
    type Command = ();
    type Placement = ();
    type Settings = bool;
    fn initialize(&mut self, _: &Live, _: &Past, _: &bool) -> Result<(), &'static str> {
        Ok(())
    }
    fn update(&mut self, _: View<'_, bool>, event: Event<()>) -> Result<bool, &'static str> {
        self.updates += 1;
        if matches!(event, Event::Command(())) {
            return Err("aborted update");
        }
        Ok(true)
    }
    fn propose(&mut self, view: View<'_, bool>, out: &mut Proposal) -> Result<(), &'static str> {
        self.proposals += 1;
        for window in view.live.windows() {
            out.target(Target::Hidden(window.id));
        }
        if *view.settings {
            out.focus = Some(WindowId(1));
        }
        Ok(())
    }
}

#[test]
fn coalesce_changes_and_quarantine_a_failed_policy() {
    let mut engine = Engine::new(Probe::default(), false);
    let r = Rect {
        x: 0,
        y: 0,
        width: 800,
        height: 600,
    };
    let mut output = Output {
        id: OutputId(1),
        area: r,
        usable: Some(r),
    };
    engine
        .dispatch([
            Event::Change(Change::Connect(output)),
            Event::Change(Change::Open(Window::new(WindowId(1)))),
            Event::Navigate(Direction::Left),
        ])
        .unwrap();
    let calls = |e: &Engine<Probe>| (e.policy().updates, e.policy().proposals);
    assert_eq!(calls(&engine), (3, 1));
    engine.configure(false);
    for _ in 0..100 {
        engine.dispatch([]).unwrap();
        engine
            .dispatch([Event::Change(Change::Output(output))])
            .unwrap();
    }
    assert_eq!(calls(&engine), (3, 1));
    output.usable = Some(Rect { height: 500, ..r });
    engine
        .dispatch([Event::Change(Change::Output(output)); 2])
        .unwrap();
    assert_eq!(calls(&engine), (4, 2));
    engine.configure(true);
    assert_eq!(
        engine.dispatch([]),
        Err(Error::Invalid(Invalid::Focus(WindowId(1))))
    );
    assert!(engine.failed());
    assert_eq!(engine.decisions().focus(), None);
    assert_eq!(
        engine.dispatch([
            Event::Change(Change::Close(WindowId(1))),
            Event::Change(Change::Open(Window::new(WindowId(2))))
        ]),
        Err(Error::Failed)
    );
    assert_eq!(calls(&engine), (4, 3));
    let mut fresh = Engine::from_inventory(
        Scrolling::default(),
        Settings::default(),
        engine.into_inventory(),
    );
    assert_eq!(fresh.dispatch([]).unwrap().focus(), Some(WindowId(2)));
}

fn connect<C, P>(n: u64) -> Event<C, P> {
    let area = Rect {
        x: 0,
        y: 0,
        width: 800,
        height: 600,
    };
    Event::Change(Change::Connect(Output {
        id: OutputId(n),
        area,
        usable: Some(area),
    }))
}

#[test]
fn only_a_reported_workspace_reaches_the_policy() {
    let mut silent = Engine::new(Probe::default(), false);
    silent.dispatch([connect(1)]).unwrap();
    assert_eq!(silent.policy().updates, 1);
    silent.dispatch([Event::Workspace(OutputId(1), 1)]).unwrap();
    assert_eq!((silent.policy().updates, silent.dirty()), (1, false));

    let mut engine = Engine::new(Scrolling::default(), Settings::default());
    let open = |n| Event::Change(Change::Open(Window::new(WindowId(n))));
    let go = |number| {
        Event::Command(Command::Workspace {
            number,
            carry: false,
        })
    };
    engine
        .dispatch([connect(1), connect(2), open(1), go(5), open(2)])
        .unwrap();
    let list = |e: &Engine<Scrolling>| -> Vec<_> {
        let spaces = e.decisions().workspaces().iter();
        spaces.map(|w| (w.output.0, w.number, w.shown)).collect()
    };
    assert_eq!(list(&engine), [(1, 1, false), (1, 5, true), (2, 1, true)]);
    assert!(!engine.push(Event::Workspace(OutputId(1), 5)).unwrap());
    assert!(!engine.push(Event::Workspace(OutputId(1), 2)).unwrap());
    engine.dispatch([Event::Workspace(OutputId(2), 1)]).unwrap();
    assert_eq!(engine.decisions().active(), Some(OutputId(2)));
    engine.dispatch([Event::Workspace(OutputId(1), 1)]).unwrap();
    assert_eq!(engine.decisions().focus(), Some(WindowId(1)));
    assert_eq!(list(&engine), [(1, 1, true), (1, 5, false), (2, 1, true)]);
    // Every window on a workspace of its own must never break the layout.
    let mut events = vec![];
    for n in 3..200 {
        events.extend([go(n as u32 + 10), open(n)]);
    }
    engine.dispatch(events).unwrap();
    assert_eq!(list(&engine).len(), wadi::wm::Workspace::LIMIT);
    // What the displays show is part of the list, whatever is left out.
    let shown = list(&engine).into_iter().filter(|w| w.2);
    assert!(shown.map(|w| (w.0, w.1)).eq([(1, 209), (2, 1)]));
}

#[test]
fn rejected_ordered_buffer_keeps_the_previous_placements_and_stack() {
    let mut engine = Engine::<Scrolling>::default();
    let area = Rect {
        x: 0,
        y: 0,
        width: 1200,
        height: 800,
    };
    let batch = engine
        .dispatch([
            Event::Change(Change::Connect(Output {
                id: OutputId(1),
                area,
                usable: Some(area),
            })),
            Event::Change(Change::Open(Window::new(WindowId(1)))),
            Event::Change(Change::Open(Window::new(WindowId(2)))),
            Event::Navigate(Direction::Left),
        ])
        .unwrap();
    let targets = batch.targets().to_vec();
    assert_eq!(batch.stack(), &[WindowId(2), WindowId(1)]);
    // Probe replaces both targets in ID order, then asks to focus a hidden one.
    let mut invalid = Engine::from_inventory(Probe::default(), true, engine.into_inventory());
    assert_eq!(
        invalid.finish(),
        Err(Error::Invalid(Invalid::Focus(WindowId(1))))
    );
    assert_eq!(invalid.decisions().targets(), targets);
    assert_eq!(invalid.decisions().focus(), Some(WindowId(1)));
    assert_eq!(invalid.decisions().stack(), &[WindowId(2), WindowId(1)]);
}

#[test]
fn failed_update_still_consumes_later_facts() {
    let mut engine = Engine::new(Probe::default(), false);
    let result = engine.dispatch([
        Event::Command(()),
        Event::Change(Change::Open(Window::new(WindowId(1)))),
    ]);
    assert_eq!(result, Err(Error::Policy("aborted update")));
    assert_eq!(engine.live().windows().len(), 1);
    assert_eq!(engine.policy().updates, 1);
    assert_eq!(engine.policy().proposals, 0);
}

#[test]
fn drag_deltas_cannot_follow_a_transfer_or_a_closed_dialog() {
    use wadi::desktop::{DragKind, Placement};
    let mut engine = Engine::<Scrolling>::default();
    let output = |id, x| {
        let area = Rect {
            x,
            y: 0,
            width: 1000,
            height: 700,
        };
        Output {
            id: OutputId(id),
            area,
            usable: Some(area),
        }
    };
    let parent = Window::new(WindowId(1));
    let mut dialog = Window::new(WindowId(2));
    dialog.parent = Some(parent.id);
    dialog.hints.max_width = 250;
    let batch = engine
        .dispatch([
            Event::Change(Change::Connect(output(1, 0))),
            Event::Change(Change::Connect(output(2, 1000))),
            Event::Change(Change::Open(parent)),
            Event::OpenWith(
                dialog,
                Placement {
                    workspace: Some(1),
                    ..Placement::default()
                },
            ),
        ])
        .unwrap();
    let Some(Target::Placed(_, sample)) = batch.target(dialog.id) else {
        panic!("missing dialog")
    };
    assert!(sample.floating);
    assert_eq!(sample.width, 250);
    let begin = Event::BeginDrag {
        sample,
        moving: false,
        kind: DragKind::Move,
        grip: (0, 0),
    };
    engine.push(begin).unwrap();
    assert!(engine.policy().dragging(dialog.id));
    engine
        .push(Event::Change(Change::Disconnect(OutputId(1))))
        .unwrap();
    assert!(!engine.policy().dragging(dialog.id));
    let delta = Event::Drag {
        id: dialog.id,
        delta: (25, 50),
    };
    assert!(!engine.push(delta).unwrap());
    let batch = engine.dispatch([Event::EndDrag(dialog.id), begin]).unwrap();
    let Some(Target::Placed(output, sample)) = batch.target(dialog.id) else {
        panic!("dialog lost on unplug")
    };
    assert_eq!(output, OutputId(2));
    assert!(!engine.policy().dragging(dialog.id));
    engine
        .push(Event::BeginDrag {
            sample,
            moving: false,
            kind: DragKind::Move,
            grip: (0, 0),
        })
        .unwrap();
    assert!(engine.policy().dragging(dialog.id));
    engine
        .push(Event::Change(Change::Close(dialog.id)))
        .unwrap();
    assert!(!engine.push(delta).unwrap());
    let batch = engine.dispatch([Event::EndDrag(dialog.id)]).unwrap();
    assert_eq!(batch.focus(), Some(parent.id));
    assert_eq!(batch.stack(), [parent.id]);
    assert_eq!(engine.live().windows(), [parent]);
}
