use super::*;
use crate::{
    config::{Config, WindowInfo},
    input::Key,
    wm::{Profile, Shortcut},
};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use std::path::PathBuf;
use wadi_engine::{
    Accepted, Change, DragKind, Inventory, Output, OutputId, Rect, Target, Window, WindowId as W,
};

#[test]
fn worker_process() {
    if std::env::var_os("WADI_CHILD_TEST").is_none() {
        return;
    }
    let path = std::env::var_os("WADI_TEST_PROFILE").map(PathBuf::from);
    serve(
        path.as_deref(),
        std::env::var_os("WADI_TEST_DEFAULTS").is_some(),
        std::env::var("WADI_TEST_NAMED")
            .ok()
            .zip(std::env::var("WADI_TEST_RUNNING").ok())
            .map(|(named, running)| Setup { named, running }),
    )
    .unwrap();
}

struct Pair {
    sample: [u128; 6],
    embedded: Runner,
    profile: Profile,
    worker: Worker,
    host: Inventory,
}
impl Pair {
    fn new(path: &Path) -> Self {
        let (embedded, profile) = Runner::new(Config::load(Some(path)).unwrap(), Some(path));
        let worker = Worker::start(Some(path), false, None).unwrap();
        assert_ne!(worker.stamp.session, u64::from(std::process::id()));
        Self {
            sample: [0; 6],
            embedded,
            profile,
            worker,
            host: Inventory::default(),
        }
    }
    fn binding(&self, spec: &str) -> Input {
        let key = Key::parse(spec).unwrap();
        let (_, binding) = self
            .profile
            .keys
            .iter()
            .find(|(k, _)| Key::from(*k) == key)
            .unwrap();
        let Shortcut::Policy(index) = binding.shortcut else {
            panic!("missing policy binding")
        };
        Input::Binding(index)
    }
    #[track_caller]
    fn step(&mut self, events: &[Input]) -> Result<Accepted, String> {
        let start = Instant::now();
        self.worker.send(events).unwrap();
        let mut fds = [PollFd::new(self.worker.socket(), PollFlags::IN)];
        assert_eq!(
            poll(
                &mut fds,
                Some(&Timespec {
                    tv_sec: 5,
                    tv_nsec: 0
                })
            )
            .unwrap(),
            1
        );
        let (reply, obsolete) = self.worker.receive().unwrap().unwrap();
        let round_trip = start.elapsed();
        let start = Instant::now();
        let local = self.embedded.apply(events).cloned();
        let channel = &self.worker.channel;
        self.sample = [
            start.elapsed().as_nanos(),
            round_trip.as_nanos(),
            channel.sent.0,
            channel.received.0,
            channel.sent.1 as u128,
            channel.received.1 as u128,
        ];
        assert!(!obsolete);
        if reply.stamp.sequence == 1 {
            assert_eq!(reply.profile.as_ref(), Some(&self.profile))
        }
        if reply.stamp.sequence > 1 {
            assert_eq!(reply.profile, self.embedded.profile);
            if let Some(profile) = self.embedded.profile.take() {
                self.profile = profile;
            }
        }
        assert_eq!(local.as_ref().err(), reply.result.as_ref().err());
        for event in events.iter().cloned() {
            let change = match event {
                Input::Change(change) => change,
                Input::Open(w, ..) => Change::Open(w),
                _ => continue,
            };
            self.host.apply(change).unwrap();
        }
        let snapshot = reply.result?;
        snapshot.publish(&mut self.host).unwrap();
        let local = local.unwrap();
        assert_eq!(
            &local,
            self.host.accepted(),
            "transaction {}",
            reply.stamp.sequence
        );
        assert_eq!(
            self.host.live().windows(),
            self.embedded.active.live().windows()
        );
        assert_eq!(
            self.host.live().outputs(),
            self.embedded.active.live().outputs()
        );
        Ok(local)
    }
}

fn connect(id: u64, x: i32) -> Input {
    let area = Rect {
        x,
        y: 20,
        width: 800,
        height: 600,
    };
    Input::Change(Change::Connect(Output {
        id: OutputId(id),
        area,
        usable: Some(area),
    }))
}
fn open(id: u64) -> Input {
    Input::Change(Change::Open(Window::new(W(id))))
}

#[test]
fn scrolling_replay_in_child() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("init.lua");
    std::fs::write(
        &path,
        "require('wadi').layout{column_width_px=600,center_focused_column=true}",
    )
    .unwrap();
    let mut p = Pair::new(&path);
    let area = Rect {
        x: 100,
        y: 40,
        width: 1000,
        height: 720,
    };
    p.step(&[Input::Change(Change::Connect(Output {
        id: OutputId(1),
        area,
        usable: Some(area),
    }))])
    .unwrap();
    for id in 1..=3 {
        p.step(&[open(id)]).unwrap();
    }
    for spec in ["Super+H", "Super+2", "Super+1"] {
        p.step(&[p.binding(spec)]).unwrap();
    }
    let end = p.step(&[Input::Change(Change::Close(W(2)))]).unwrap();
    assert_eq!(p.step(&[]).unwrap(), end);
    assert_eq!(end.focus(), Some(W(3)));
    assert_eq!(end.stack(), [W(1), W(3)]);
    let Some(Target::Placed(_, left)) = end.target(W(1)) else {
        panic!()
    };
    assert_eq!(left.frame((596, 696)).unwrap().clip.width, 190);
}

#[test]
fn workspaces_and_requests_cross_the_boundary() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("init.lua");
    std::fs::write(&path, "require('wadi')").unwrap();
    let mut p = Pair::new(&path);
    let two = p.binding("Super+2");
    // The pair compares every decision, with its workspaces.
    p.step(&[connect(1, -800), connect(2, 0), open(1)]).unwrap();
    p.step(&[two, open(2)]).unwrap();
    let show = |output, number| Input::Workspace(OutputId(output), number);
    let d = p.step(&[show(1, 1)]).unwrap();
    assert_eq!((d.groups().len(), d.focus()), (3, Some(W(1))));
    assert_eq!(p.step(&[show(1, 5), show(3, 1)]).unwrap(), d);
    let d = p.step(&[show(2, 1)]).unwrap();
    assert_eq!((d.active(), d.focus()), (Some(OutputId(2)), None));
}

#[test]
fn maximized_and_minimized_windows_cross_the_boundary() {
    let scrolling = tempfile::tempdir().unwrap();
    let init = scrolling.path().join("init.lua");
    std::fs::write(&init, "require('wadi')").unwrap();
    let floating = ["examples/floating-rust.lua", "examples/floating.lua"];
    for (path, able) in [(init.as_path(), false)]
        .into_iter()
        .chain(floating.map(|path| (Path::new(path), true)))
    {
        let mut p = Pair::new(path);
        let wish = |id| {
            let info = Box::new(WindowInfo::default());
            Input::Open(Window::new(W(id)), info, true)
        };
        p.step(&[connect(1, 0)]).unwrap();
        let maximized = |d: &Accepted, id| match d.target(W(id)) {
            Some(Target::Placed(_, slot)) => slot.maximized,
            _ => false,
        };
        let d = p.step(&[wish(1), open(2)]).unwrap();
        assert_eq!((maximized(&d, 1), maximized(&d, 2)), (able, false));
        let d = p.step(&[Input::Maximize(W(2), true)]).unwrap();
        assert_eq!(maximized(&d, 2), able);
        let d = p.step(&[Input::Minimize(W(2))]).unwrap();
        let away = d.target(W(2)) == Some(Target::Minimized(W(2)));
        assert_eq!((away, d.focus()), (able, Some(W(2 - u64::from(able)))));
        let d = p.step(&[Input::Reveal(W(2))]).unwrap();
        assert_eq!((maximized(&d, 2), d.focus()), (able, Some(W(2))));
    }
}

fn floating(path: &str) -> Vec<Accepted> {
    let mut p = Pair::new(Path::new(path));
    let mut log = vec![p.step(&[connect(1, -800), connect(2, 0)]).unwrap()];
    for id in 1..=3 {
        log.push(p.step(&[open(id)]).unwrap());
    }
    let Some(Target::Placed(_, sample)) = p.host.accepted().target(W(3)) else {
        panic!()
    };
    log.push(
        p.step(&[
            Input::BeginDrag {
                sample,
                moving: false,
                kind: DragKind::Move,
                grip: (0, 0),
            },
            Input::Drag {
                id: W(3),
                delta: (-5, 0),
            },
            Input::Drag {
                id: W(3),
                delta: (-60, -40),
            },
            Input::EndDrag(W(3)),
        ])
        .unwrap(),
    );
    for spec in ["Super+L", "Super+H"] {
        log.push(p.step(&[p.binding(spec)]).unwrap());
    }
    log.push(
        p.step(&[Input::Focus(W(1)), p.binding("Super+Space")])
            .unwrap(),
    );
    log.push(p.step(&[Input::Change(Change::Close(W(1)))]).unwrap());
    for _ in 0..20 {
        log.push(p.step(&[]).unwrap());
    }
    for id in 1..=2 {
        log.push(
            p.step(&[Input::Change(Change::Disconnect(OutputId(id)))])
                .unwrap(),
        );
    }
    log.push(p.step(&[connect(3, 50)]).unwrap());
    assert_eq!(log.last().unwrap().stack(), [W(2), W(3)]);
    log
}
/// The files of each kind of WM, and one in Lua that never says what it chose.
fn every_wm(dir: &Path) -> Vec<PathBuf> {
    let (init, plugin) = (dir.join("scrolling.lua"), dir.join("quiet.lua"));
    std::fs::write(&init, "require('wadi')").unwrap();
    std::fs::write(
        &plugin,
        "local w=require('wadi') w.use(w.lua('policy.lua'))",
    )
    .unwrap();
    let policy = r#"
        local chosen
        return {
            descriptor = {id = 'quiet', version = 1, actions = {}},
            initialize = function() end,
            update = function(view, e)
                local windows = view.live.windows
                if e.kind == 'open' then chosen = #windows end
                if e.kind == 'navigate' then chosen = e.direction == 'left' and 1 or 2 end
                if e.kind == 'close' then chosen = nil end
                return true
            end,
            propose = function(view)
                local o, targets = view.live.outputs[1], {}
                for i, w in ipairs(view.live.windows) do
                    targets[i] = {id = w.id, output = o.id, x = 0, y = 0,
                        width = o.usable.width, height = o.usable.height, border = 0}
                end
                local w = view.live.windows[chosen]
                return {targets = targets, active = o and o.id, focus = w and w.id, hide_rest = true}
            end}"#;
    std::fs::write(dir.join("policy.lua"), policy).unwrap();
    let plugins = std::path::absolute("share/wadi/plugins").unwrap();
    std::os::unix::fs::symlink(plugins, dir.join("plugins")).unwrap();
    let floating = ["examples/floating-rust.lua", "examples/floating.lua"];
    let floating = floating.iter().map(PathBuf::from);
    [init].into_iter().chain(floating).chain([plugin]).collect()
}

fn grab(d: &Accepted, id: u64, moved: i32) -> Input {
    let Some(Target::Placed(_, mut sample)) = d.target(W(id)) else {
        panic!("window {id} is hidden")
    };
    sample.width += moved;
    Input::BeginDrag {
        sample,
        moving: false,
        kind: DragKind::Move,
        grip: (0, 0),
    }
}

#[test]
fn a_window_that_opens_during_a_drag_ends_it() {
    let dir = tempfile::tempdir().unwrap();
    for path in &every_wm(dir.path())[..3] {
        let mut p = Pair::new(path);
        let d = p.step(&[connect(1, 0), open(1)]).unwrap();
        let d = p.step(&[grab(&d, 1, 0)]).unwrap();
        assert_eq!(d.grab(), Some(W(1)), "{path:?}");
        // The host never accepts a grab of a window without the focus.
        let d = p.step(&[open(2)]).unwrap();
        assert_eq!((d.focus(), d.grab()), (Some(W(2)), None), "{path:?}");
        // The button is still down. The next press is a new grab.
        let d = p.step(&[Input::Focus(W(1))]).unwrap();
        assert_eq!((d.focus(), d.grab()), (Some(W(1)), None), "{path:?}");
        let d = p.step(&[Input::EndDrag(W(1)), grab(&d, 1, 0)]).unwrap();
        assert_eq!(d.grab(), Some(W(1)), "{path:?}");
        let d = p.step(&[Input::Change(Change::Close(W(1)))]).unwrap();
        assert_eq!(d.grab(), None, "{path:?}");
    }
}

#[test]
fn a_drag_that_the_wm_refuses_moves_nothing() {
    let dir = tempfile::tempdir().unwrap();
    for (i, path) in every_wm(dir.path()).iter().enumerate() {
        let quiet = i == 3;
        let mut p = Pair::new(path);
        let before = p.step(&[connect(1, 0), connect(2, 800), open(1)]).unwrap();
        let stale = match (i, before.target(W(1))) {
            (1 | 2, Some(Target::Placed(_, slot))) => {
                // Floating refuses a picture from a display that looks different now.
                let mut area = slot.work_area();
                area.width -= 100;
                let outer = slot.outer_rect().unwrap();
                let sample = wadi_engine::Slot::new(W(1), area, outer, slot.border, slot.raised);
                Input::BeginDrag {
                    sample: sample.unwrap(),
                    moving: false,
                    kind: DragKind::Move,
                    grip: (0, 0),
                }
            }
            _ => grab(&before, 1, 1),
        };
        let drag = Input::Drag {
            id: W(1),
            delta: (-60, 40),
        };
        for event in [stale, drag.clone(), Input::EndDrag(W(1))] {
            let after = p.step(std::slice::from_ref(&event)).unwrap();
            assert_eq!(after, before, "{path:?}, {event:?}");
        }
        let d = p.step(&[grab(&before, 1, 0)]).unwrap();
        assert_eq!(d.grab().is_some(), !quiet, "{path:?}");
        let d = p.step(&[drag]).unwrap();
        assert_eq!(d.targets() == before.targets(), quiet, "{path:?}");
    }
}

#[test]
fn a_fullscreen_shortcut_in_a_function_takes_the_window_it_just_chose() {
    use crate::wm::Manager;
    let dir = tempfile::tempdir().unwrap();
    for path in every_wm(dir.path()) {
        let source = std::fs::read_to_string(&path).unwrap();
        let source = source
            + "\nlocal w = require('wadi')
               w.bind('Super+A', function() w.focus_left() w.toggle_fullscreen() w.focus_right() end)
               w.bind('Super+B', w.toggle_fullscreen)";
        let path = dir.path().join("init.lua");
        std::fs::write(&path, source).unwrap();
        for embedded in [true, false] {
            let mut m = Manager::new(embedded, Some(&path)).unwrap();
            for event in [connect(1, 0), open(1), open(2)] {
                settle(&mut m, event);
            }
            assert_eq!(m.accepted().focus(), Some(W(2)));
            let mut press = |key: &str| {
                let Shortcut::Policy(id) = m.keys[&Key::parse(key).unwrap()].shortcut else {
                    panic!("{key} has no function")
                };
                settle(&mut m, Input::Binding(id));
                std::mem::take(&mut m.fullscreen)
            };
            assert_eq!(press("Super+B"), [W(2)], "embedded {embedded}");
            assert_eq!(press("Super+A"), [W(1)], "embedded {embedded}");
            // Without a window there is nothing to do.
            for id in [1, 2] {
                settle(&mut m, Input::Change(Change::Close(W(id))));
            }
            let Shortcut::Policy(id) = m.keys[&Key::parse("Super+B").unwrap()].shortcut else {
                unreachable!()
            };
            settle(&mut m, Input::Binding(id));
            assert!(m.fullscreen.is_empty());
        }
    }
}

#[test]
fn after_a_switch_no_shortcut_runs_an_action_of_the_old_wm() {
    use crate::wm::Manager;
    let dir = tempfile::tempdir().unwrap();
    let files = every_wm(dir.path());
    let path = dir.path().join("init.lua");
    let strangers = "
        local w = require('wadi')
        w.bind('Super+A', function()
            for name, run in pairs(w) do
                if name:find('^move_') or name:find('stack') or name:find('workspace') then
                    pcall(run)
                end
            end
            w.move_to_workspace(3) w.column_width(0.9) w.widen() w.toggle_floating()
        end)";
    for embedded in [true, false] {
        std::fs::write(
            &path,
            "local w = require('wadi') w.bind('Super+B', w.stack_left)",
        )
        .unwrap();
        let mut m = Manager::new(embedded, Some(&path)).unwrap();
        for event in [connect(1, 0), connect(2, 800), open(1), open(2)] {
            settle(&mut m, event);
        }
        let shortcut = |m: &Manager, key: &str| {
            let Shortcut::Policy(id) = m.keys[&Key::parse(key).unwrap()].shortcut else {
                panic!("{key} belongs to no window manager")
            };
            id
        };
        let old = shortcut(&m, "Super+B");
        for file in &files[1..] {
            let source = std::fs::read_to_string(file).unwrap() + strangers;
            std::fs::write(&path, source).unwrap();
            let reload = shortcut(&m, "Super+Shift+R");
            settle(&mut m, Input::Binding(reload));
            assert!(!m.keys.contains_key(&Key::parse("Super+B").unwrap()));
            let before = m.accepted().clone();
            for id in [old, shortcut(&m, "Super+A")] {
                settle(&mut m, Input::Binding(id));
                assert_eq!(m.accepted(), &before, "{file:?}, {embedded}");
            }
        }
    }
}

#[test]
fn a_shortcut_keeps_its_number_while_it_means_the_same() {
    use crate::wm::Manager;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("init.lua");
    let start = "local w = require('wadi') ";
    for embedded in [true, false] {
        let write = |more: &str| std::fs::write(&path, format!("{start}{more}")).unwrap();
        write("w.bind('F1', w.stack_left) w.bind('F2', w.stack_left)");
        let mut m = Manager::new(embedded, Some(&path)).unwrap();
        settle(&mut m, connect(1, 0));
        let number = |m: &Manager, key: &str| match m.keys[&Key::parse(key).unwrap()].shortcut {
            Shortcut::Policy(id) => id,
            _ => panic!("{key} belongs to no window manager"),
        };
        let mut reload = |more: &str, keys: [&str; 2]| {
            let before = keys.map(|key| number(&m, key));
            write(more);
            let reload = number(&m, "Super+Shift+R");
            settle(&mut m, Input::Binding(reload));
            let after = keys.map(|key| number(&m, key));
            [before[0] == after[0], before[1] == after[1]]
        };
        // F1 is the same, and F2 is another action.
        let more = "w.bind('F1', w.stack_left) w.bind('F2', w.split_right) w.layout {gaps = 9}";
        assert_eq!(reload(more, ["F1", "F2"]), [true, false]);
        // A workspace is more than its action.
        assert_eq!(reload("", ["Super+1", "Super+2"]), [true, true]);
        // A function can be another one, even if it looks the same.
        let more = "w.bind('Super+1', function() end)";
        assert_eq!(reload(more, ["Super+1", "Super+2"]), [false, true]);
        assert_eq!(reload(more, ["Super+1", "Super+2"]), [false, true]);
    }
}

#[test]
fn floating_overlap_and_survivors_in_child() {
    assert_eq!(
        floating("examples/floating-rust.lua"),
        floating("examples/floating.lua")
    );
}

#[test]
fn invalid_lua_decision_has_identical_failure() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("init.lua");
    std::fs::write(&path, "local w=require('wadi'); w.use(w.lua('policy.lua'))").unwrap();
    std::fs::write(
        tmp.path().join("policy.lua"),
        r#"
 return {descriptor={id='invalid',version=1,actions={}},
 initialize=function() end,update=function() return true end,
 propose=function(view)
 if #view.live.windows==0 then return {targets={}} end
 return {targets={{id='999',hidden=true}}}
 end}"#,
    )
    .unwrap();
    let mut pair = Pair::new(&path);
    pair.step(&[connect(1, 0)]).unwrap();
    let error = pair.step(&[open(u64::MAX)]).unwrap_err();
    assert!(error.contains("Invalid(Window"), "{error}");
    assert_eq!(pair.host.accepted(), pair.embedded.active.accepted());
}

fn test_socket() -> (Worker, Channel) {
    let (a, b) = UnixDatagram::pair().unwrap();
    (
        Worker {
            channel: Channel::new(a),
            child: None,
            stamp: Stamp {
                session: 22,
                sequence: 0,
            },
            limit: limit(),
            deadline: None,
            pending: VecDeque::new(),
        },
        Channel::new(b),
    )
}
#[test]
fn queue_preserves_lifecycle_and_bounds_cumulative_motion() {
    let (mut w, mut peer) = test_socket();
    w.submit(open(1)).unwrap();
    for x in 0..1000 {
        w.submit(Input::Drag {
            id: W(1),
            delta: (x, 0),
        })
        .unwrap();
    }
    w.submit(Input::Change(Change::Close(W(1)))).unwrap();
    w.submit(open(2)).unwrap();
    assert_eq!(w.pending.len(), 3);
    assert!(matches!(
        w.pending[0],
        Input::Drag {
            delta: (999, 0),
            ..
        }
    ));
    for seq in 1..=4 {
        let request: Request = peer.recv().unwrap();
        assert_eq!(request.stamp.sequence, seq);
        let event = request.batch.into_iter().next().unwrap().decode().unwrap();
        match seq {
            1 | 4 => assert!(matches!(event, Input::Change(Change::Open(_)))),
            2 => assert!(matches!(
                event,
                Input::Drag {
                    delta: (999, 0),
                    ..
                }
            )),
            _ => assert!(matches!(event, Input::Change(Change::Close(W(1))))),
        }
        peer.send(&Reply {
            report: None,
            state: Default::default(),
            fullscreen: Vec::new(),
            #[cfg(feature = "nested-fixture")]
            calls: [0; 3],
            stop: false,
            launches: Vec::new(),
            asks: Vec::new(),
            stamp: request.stamp,
            result: Err("test".into()),
            profile: None,
        })
        .unwrap();
        assert_eq!(w.receive().unwrap().unwrap().1, seq < 4);
    }
    for _ in 0..=QUEUE {
        w.submit(Input::Focus(W(2))).unwrap();
    }
    assert!(w.submit(open(3)).is_err());
}
#[test]
fn an_answer_that_waits_to_be_read_is_not_late() {
    let (mut w, mut peer) = test_socket();
    assert!(!w.overdue());
    w.submit(open(1)).unwrap();
    assert!(!w.overdue());
    // The host comes back after the limit.
    w.deadline = Some(Instant::now());
    assert!(w.overdue());
    let request: Request = peer.recv().unwrap();
    peer.send(&Reply {
        report: None,
        state: Default::default(),
        fullscreen: Vec::new(),
        #[cfg(feature = "nested-fixture")]
        calls: [0; 3],
        stop: false,
        launches: Vec::new(),
        asks: Vec::new(),
        stamp: request.stamp,
        result: Err("test".into()),
        profile: None,
    })
    .unwrap();
    assert!(!w.overdue());
    assert!(w.receive().unwrap().is_some());
    assert!(!w.overdue());
}
#[test]
fn rejects_stale_session_sequence_and_excess_data() {
    for stamp in [
        Stamp {
            session: 21,
            sequence: 1,
        },
        Stamp {
            session: 22,
            sequence: 0,
        },
    ] {
        let (mut w, mut peer) = test_socket();
        w.submit(open(1)).unwrap();
        peer.send(&Reply {
            report: None,
            state: Default::default(),
            fullscreen: Vec::new(),
            #[cfg(feature = "nested-fixture")]
            calls: [0; 3],
            stop: false,
            launches: Vec::new(),
            asks: Vec::new(),
            stamp,
            result: Err("test".into()),
            profile: None,
        })
        .unwrap();
        assert!(w.receive().is_err());
    }
    let (mut w, mut peer) = test_socket();
    assert!(peer.send(&vec![1u8; LIMIT]).is_err());
    peer.socket.send(&vec![0; LIMIT + 1]).unwrap();
    assert!(w.receive().is_err());
}

#[test]
fn reload_keeps_history_and_rejects_bad_trials_in_both_modes() {
    use std::fs;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("init.lua");
    let lua = dir.path().join("plugins/floating/init.lua");
    fs::create_dir_all(lua.parent().unwrap()).unwrap();
    let source = fs::read_to_string("share/wadi/plugins/floating/init.lua").unwrap();
    fs::write(&lua, &source).unwrap();
    fs::write(&path, "require('wadi')").unwrap();
    let mut p = Pair::new(&path);
    p.step(&[connect(1, 0), open(1), open(2), open(3)]).unwrap();
    let x = |d: &Accepted| {
        let Some(Target::Placed(_, slot)) = d.target(W(3)) else {
            panic!()
        };
        slot.local_rect().unwrap().x
    };
    for file in ["examples/floating-rust.lua", "examples/floating.lua"] {
        let profile = fs::read_to_string(file).unwrap();
        fs::write(&path, &profile).unwrap();
        let first = p.step(&[p.binding("Super+Shift+R")]).unwrap();
        assert_eq!(x(&first), 120);
        let moved = p.step(&[p.binding("Super+Shift+L")]).unwrap();
        assert_eq!(x(&moved), 152);
        for text in [
            profile.replace("= 12", "= 15"),
            format!("{profile}\n-- unrelated edit"),
        ] {
            fs::write(&path, text).unwrap();
            assert_eq!(p.step(&[p.binding("Super+Shift+R")]).unwrap(), moved);
        }
        for bad in [
            "broken(".to_string(),
            "require('wadi.wm.missing').new()".to_string(),
            profile.replace("= 12", "= -1"),
            profile.replace("move_left", "missing_action"),
        ] {
            fs::write(&path, bad).unwrap();
            assert_eq!(p.step(&[p.binding("Super+Shift+R")]).unwrap(), moved);
            assert_eq!(x(&p.step(&[p.binding("Super+Shift+H")]).unwrap()), 120);
            assert_eq!(p.step(&[p.binding("Super+Shift+L")]).unwrap(), moved);
        }
        fs::write(&path, profile).unwrap();
    }
    let old = p.binding("Super+Shift+L");
    for code in [
        "invalid(".into(),
        source.replace(
            "local function propose(view)",
            "local function propose(view) error('candidate failed')",
        ),
    ] {
        fs::write(&lua, code).unwrap();
        assert_eq!(x(&p.step(&[p.binding("Super+Shift+R")]).unwrap()), 152);
    }
    fs::write(&lua, source.replace("* 40", "* 45")).unwrap();
    let replaced = p.step(&[p.binding("Super+Shift+R")]).unwrap();
    assert_eq!(x(&replaced), 135);
    assert_eq!(p.step(&[old]).unwrap(), replaced);
    assert_eq!(x(&p.step(&[p.binding("Super+Shift+L")]).unwrap()), 167);
    fs::write(&path, "require('wadi')").unwrap();
    let end = p.step(&[p.binding("Super+Shift+R")]).unwrap();
    assert!(matches!(end.target(W(3)),Some(Target::Placed(_,s)) if !s.raised));
}

fn settle(manager: &mut crate::wm::Manager, input: Input) {
    if manager.dispatch(input).unwrap() {
        return;
    }
    wait(manager);
}

fn wait(manager: &mut crate::wm::Manager) {
    while manager.busy() {
        let mut fds = [PollFd::new(manager.socket().unwrap(), PollFlags::IN)];
        let limit = Timespec {
            tv_sec: 5,
            tv_nsec: 0,
        };
        assert_eq!(poll(&mut fds, Some(&limit)).unwrap(), 1);
        manager.receive().unwrap();
    }
}

#[test]
fn both_modes_hand_launches_and_keyboard_settings_to_the_host() {
    use crate::wm::{Ask, Manager};
    use std::fs;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("init.lua");
    let script = |keyboard: &str| {
        format!(
            "local w=require('wadi')
             w.keyboard {{{keyboard}}}
             w.bind('Super+A', function() w.spawn('one','two words') w.spawn('three') end)
             w.bind('Super+B', w.reload)
             w.idle {{lock=60}}
             w.bind('Super+D', w.lock)
             w.bind('Super+E', function() w.displays_off() w.lock() end)
             w.bind('Super+C', function() w.spawn('big', string.rep('x',4096), string.rep('x',4096),
                 string.rep('x',4096), string.rep('x',4096)) w.spawn('small') end)"
        )
    };
    for embedded in [true, false] {
        fs::write(&path, script("layout='us,fr',typing_rate=30")).unwrap();
        let mut m = Manager::new(embedded, Some(&path)).unwrap();
        settle(&mut m, connect(1, 0));
        let first = m.keyboard.take().unwrap();
        assert_eq!((first.layout.as_str(), first.typing_rate), ("us,fr", 30));
        let press = |m: &mut Manager, key: &str| {
            let Shortcut::Policy(id) = m.keys[&Key::parse(key).unwrap()].shortcut else {
                panic!()
            };
            settle(m, Input::Binding(id));
        };
        press(&mut m, "Super+A");
        assert_eq!(
            std::mem::take(&mut m.launches),
            [vec!["one", "two words"], vec!["three"]]
        );
        assert_eq!(m.idle.take().unwrap().lock, Some(60));
        // A direct shortcut needs no engine. A callback has to ask.
        assert_eq!(
            m.keys[&Key::parse("Super+D").unwrap()].shortcut,
            Shortcut::Lock
        );
        press(&mut m, "Super+E");
        assert_eq!(std::mem::take(&mut m.asks), [Ask::DisplaysOff, Ask::Lock]);
        // One oversized command must not break the packet or the next one.
        press(&mut m, "Super+C");
        assert_eq!(std::mem::take(&mut m.launches), [["small"]]);
        for bad in ["layout='zz'", "options='foo:bar'", "typing_rate=101"] {
            fs::write(&path, script(bad)).unwrap();
            press(&mut m, "Super+B");
            assert!(m.keyboard.is_none(), "{bad}");
        }
        fs::write(&path, script("layout='de'")).unwrap();
        press(&mut m, "Super+B");
        assert_eq!(m.keyboard.take().unwrap().layout, "de");
        // Recovery uses default bindings but must not change the layout.
        drop(m.stop());
        m.recover(embedded, crate::wm::Restart::Defaults).unwrap();
        while m.busy() {
            let mut fds = [PollFd::new(m.socket().unwrap(), PollFlags::IN)];
            poll(&mut fds, None).unwrap();
            m.receive().unwrap();
        }
        assert!(m.keyboard.is_none());
        // The host starts bound programs itself, without asking the engine.
        let terminal = &m.keys[&Key::parse("Super+Return").unwrap()];
        assert_eq!(terminal.shortcut, Shortcut::Program(vec!["foot".into()]));
        assert!(!terminal.locked && !terminal.repeating);
    }
}

/// Kill the engine and let the host replace it, as its main loop does.
fn crash(m: &mut crate::wm::Manager, embedded: bool, meanwhile: &[Input]) {
    use crate::wm::Restart;
    if let Some(mut child) = m.stop() {
        child.wait().unwrap();
    }
    for event in meanwhile {
        m.dispatch(event.clone()).unwrap();
    }
    m.recover(embedded, Restart::Same).unwrap();
    wait(m);
}

fn named(id: u64, app: &str) -> Input {
    let info = WindowInfo {
        app_id: Some(app.into()),
        ..WindowInfo::default()
    };
    Input::Open(Window::new(W(id)), Box::new(info), false)
}

#[test]
fn each_wm_continues_after_its_process_dies() {
    use crate::wm::Manager;
    for (path, keys) in [
        (
            "examples/init.lua",
            &[
                "Super+H",
                "Super+Minus",
                "Super+Shift+2",
                "Super+1",
                "Super+Space",
            ][..],
        ),
        (
            "examples/floating-rust.lua",
            &["Super+Shift+L", "Super+Space"],
        ),
        ("examples/floating.lua", &["Super+Shift+L", "Super+Space"]),
    ] {
        for embedded in [true, false] {
            let mut m = Manager::new(embedded, Some(Path::new(path))).unwrap();
            let press = |m: &mut Manager, key: &str| match m
                .keys
                .get(&Key::parse(key).unwrap())
                .map(|b| &b.shortcut)
            {
                Some(Shortcut::Policy(id)) => settle(m, Input::Binding(*id)),
                _ => panic!("{path} has no {key}"),
            };
            for event in [connect(1, 0), connect(2, 800)] {
                settle(&mut m, event);
            }
            for id in 1..=5 {
                settle(&mut m, named(id, "app"));
            }
            for key in keys {
                press(&mut m, key);
            }
            let before = m.accepted().clone();
            let bindings = m.keys.len();
            crash(&mut m, embedded, &[]);
            assert_eq!(m.accepted(), &before, "{path}, embedded {embedded}");
            assert_eq!(m.keys.len(), bindings);
            // Continue exactly as an engine that never failed.
            let mut twin = Manager::new(true, Some(Path::new(path))).unwrap();
            for event in [connect(1, 0), connect(2, 800)] {
                settle(&mut twin, event);
            }
            for id in 1..=5 {
                settle(&mut twin, named(id, "app"));
            }
            for key in keys {
                press(&mut twin, key);
            }
            let changes = [
                Input::Change(Change::Close(W(2))),
                named(6, "wadi-scratch"),
                Input::Change(Change::Disconnect(OutputId(2))),
            ];
            for event in &changes {
                settle(&mut twin, event.clone());
            }
            crash(&mut m, embedded, &changes);
            assert_eq!(m.accepted(), twin.accepted(), "{path}, {embedded}");
            for key in keys {
                press(&mut m, key);
                press(&mut twin, key);
                assert_eq!(m.accepted(), twin.accepted(), "{path}, {embedded}, {key}");
            }
        }
    }
}

#[test]
fn unusable_state_costs_only_the_arrangement() {
    use crate::wm::Manager;
    use std::fs;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("init.lua");
    let native = "require('wadi').layout { border = 7 }";
    let floating = fs::read_to_string("examples/floating-rust.lua").unwrap();
    let border = |m: &Manager| match m.accepted().target(W(2)) {
        Some(Target::Placed(_, s)) => (s.raised, s.border),
        _ => panic!("window 2 is hidden"),
    };
    for embedded in [true, false] {
        fs::write(&path, &floating).unwrap();
        let mut m = Manager::new(embedded, Some(&path)).unwrap();
        settle(&mut m, connect(1, 0));
        // More text than one packet can carry.
        for id in 1..=20 {
            settle(&mut m, named(id, &"x".repeat(4000)));
        }
        settle(&mut m, Input::Focus(W(2)));
        assert!(border(&m).0);
        // The file now selects another WM, so the old state means nothing.
        fs::write(&path, native).unwrap();
        crash(&mut m, embedded, &[]);
        assert_eq!(border(&m), (false, 7));
        assert_eq!(m.accepted().focus(), Some(W(2)));
        let accepted = m.accepted().clone();
        crash(&mut m, embedded, &[]);
        assert_eq!(m.accepted(), &accepted);
        // A long outage drops the state and still finds every window.
        let many: Vec<_> = (21..=320).map(open).collect();
        crash(&mut m, embedded, &many);
        assert_eq!(m.accepted().targets().len(), 320);
        assert_eq!(border(&m).1, 7);
    }
}

#[test]
fn a_plugin_without_state_clears_the_state_of_another() {
    use crate::wm::Manager;
    use std::fs;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("init.lua");
    let policy = dir.path().join("plugins/floating/init.lua");
    fs::create_dir_all(policy.parent().unwrap()).unwrap();
    let source = fs::read_to_string("share/wadi/plugins/floating/init.lua").unwrap();
    let forgetful = source.replace(
        "descriptor = descriptor, state = state,",
        "descriptor = descriptor,",
    );
    assert_ne!(source, forgetful);
    fs::write(&policy, forgetful).unwrap();
    let x = |m: &Manager| match m.accepted().target(W(3)) {
        Some(Target::Placed(_, s)) => s.local_rect().unwrap().x,
        _ => panic!("window 3 is hidden"),
    };
    for embedded in [true, false] {
        fs::copy("examples/floating-rust.lua", &path).unwrap();
        let mut m = Manager::new(embedded, Some(&path)).unwrap();
        for event in [connect(1, 0), open(1), open(2), open(3)] {
            settle(&mut m, event);
        }
        let Shortcut::Policy(id) = m.keys[&Key::parse("Super+Shift+L").unwrap()].shortcut else {
            panic!()
        };
        settle(&mut m, Input::Binding(id));
        assert_eq!(x(&m), 152);
        fs::copy("examples/floating.lua", &path).unwrap();
        crash(&mut m, embedded, &[]);
        assert_eq!(x(&m), 120);
        fs::copy("examples/floating-rust.lua", &path).unwrap();
        crash(&mut m, embedded, &[]);
        assert_eq!(x(&m), 120, "restored a state from two engines ago");
    }
}

#[test]
fn a_restart_that_fails_says_where() {
    use crate::wm::{Manager, Restart};
    use std::fs;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("init.lua");
    let policy = dir.path().join("plugins/floating/init.lua");
    fs::create_dir_all(policy.parent().unwrap()).unwrap();
    fs::copy("examples/floating.lua", &path).unwrap();
    let source = fs::read_to_string("share/wadi/plugins/floating/init.lua").unwrap();
    let after = |line: &str, more: &str| {
        let at = source.find(line).unwrap() + line.len();
        let number = u32::try_from(source[..at].lines().count()).unwrap() + 1;
        let (head, tail) = source.split_at(at);
        (format!("{head}{more}\n{tail}"), number)
    };
    let deciding = after(
        "local function propose(view)\n",
        "if next(windows) then error('not today') end",
    );
    // Without saved state, it fails while it hears again what is open.
    let (text, number) = after("elseif kind == \"focus\" then\n", "error('not today')");
    let hearing = (text.replace("state = state, ", ""), number);
    assert_ne!(hearing.0, text);

    let says = |m: &mut Manager, result: crate::Result<bool>| {
        let mut failed = result.is_err();
        while !failed && m.busy() {
            let mut fds = [PollFd::new(m.socket().unwrap(), PollFlags::IN)];
            let limit = Timespec {
                tv_sec: 5,
                tv_nsec: 0,
            };
            assert_eq!(poll(&mut fds, Some(&limit)).unwrap(), 1);
            failed = m.receive().is_err();
        }
        assert!(failed);
        let fault = m.report.take().and_then(|report| report.fault);
        fault.map(|fault| (fault.file.unwrap(), fault.line.unwrap(), fault.message))
    };
    for embedded in [true, false] {
        for (text, line) in [&deciding, &hearing] {
            fs::write(&policy, text).unwrap();
            let mut m = Manager::new(embedded, Some(&path)).unwrap();
            settle(&mut m, connect(1, 0));
            let last = if line == &deciding.1 {
                open(1)
            } else {
                settle(&mut m, open(1));
                settle(&mut m, open(2));
                Input::Focus(W(1))
            };
            // Nothing changed, so the same plugin goes on.
            let Shortcut::Policy(reload) = m.keys[&Key::parse("Super+Shift+R").unwrap()].shortcut
            else {
                panic!()
            };
            settle(&mut m, Input::Binding(reload));
            let wrong = (policy.to_str().unwrap().into(), *line, "not today".into());
            let result = m.dispatch(last).map_err(Into::into);
            assert_eq!(says(&mut m, result), Some(wrong.clone()));
            drop(m.stop().map(|mut child| child.wait()));
            let result = m.recover(embedded, Restart::Same);
            assert_eq!(says(&mut m, result), Some(wrong), "embedded {embedded}");
        }
    }
}

#[test]
fn a_restart_keeps_a_switched_setup() {
    use crate::wm::{Manager, Restart};
    let dir = tempfile::tempdir().unwrap();
    for (name, text) in [
        (
            "init.lua",
            "w.setup('one') w.bind('F2', w.switch_setup('two'))",
        ),
        ("setups/one/init.lua", ""),
        ("setups/two/init.lua", ""),
    ] {
        let path = dir.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, format!("local w = require('wadi') {text}")).unwrap();
    }
    let root = dir.path().join("init.lua");
    let running = |m: &Manager| m.setup.as_ref().map(|s| s.running.clone());
    let switch = |m: &Manager| {
        let Shortcut::Policy(id) = m.keys[&Key::parse("F2").unwrap()].shortcut else {
            panic!()
        };
        Input::Binding(id)
    };
    for embedded in [true, false] {
        let mut m = Manager::new(embedded, Some(&root)).unwrap();
        settle(&mut m, connect(1, 0));
        settle(&mut m, open(1));
        assert_eq!(running(&m).as_deref(), Some("one"));
        let press = switch(&m);
        settle(&mut m, press);
        assert_eq!(running(&m).as_deref(), Some("two"));
        crash(&mut m, embedded, &[]);
        assert_eq!(running(&m).as_deref(), Some("two"));
        // Without a usable arrangement the configuration loads once more.
        m.checkpoint.damage();
        crash(&mut m, embedded, &[]);
        assert_eq!(running(&m).as_deref(), Some("two"));
        // The setup may be why the defaults became necessary.
        drop(m.stop().map(|mut child| child.wait()));
        m.recover(embedded, Restart::Defaults).unwrap();
        wait(&mut m);
        assert_eq!(running(&m), None);
    }

    // The worker switched, and died before the host could use that reply.
    let mut m = Manager::new(false, Some(&root)).unwrap();
    settle(&mut m, connect(1, 0));
    let press = switch(&m);
    m.dispatch(press).unwrap();
    m.dispatch(open(1)).unwrap();
    let mut fds = [PollFd::new(m.socket().unwrap(), PollFlags::IN)];
    let limit = Timespec {
        tv_sec: 5,
        tv_nsec: 0,
    };
    assert_eq!(poll(&mut fds, Some(&limit)).unwrap(), 1);
    assert!(!m.receive().unwrap(), "expected an obsolete reply");
    crash(&mut m, false, &[]);
    assert_eq!(running(&m).as_deref(), Some("two"));
}

#[test]
fn worker_spawn_marks_inheritable_host_handles_without_closing_them() {
    use rustix::io::{FdFlags, fcntl_getfd, fcntl_setfd};
    let handle = tempfile::tempfile().unwrap();
    fcntl_setfd(&handle, FdFlags::empty()).unwrap();
    let _worker = Worker::start(None, true, None).unwrap();
    assert!(fcntl_getfd(&handle).unwrap().contains(FdFlags::CLOEXEC));
    assert!(handle.metadata().is_ok());
}

// Run serially so the host thread and its real child can be sampled separately.
#[test]
#[ignore = "release-only private worker measurements"]
fn worker_cost() {
    use wadi_engine::Edges;
    for path in [
        "examples/init.lua",
        "examples/floating-rust.lua",
        "examples/floating.lua",
    ] {
        let mut p = Pair::new(Path::new(path));
        p.step(&[connect(1, 0), open(1), open(2), open(3)]).unwrap();
        for (label, kind) in [
            ("motion", DragKind::Move),
            (
                "resize",
                DragKind::Resize(Edges {
                    right: true,
                    bottom: true,
                    ..Edges::default()
                }),
            ),
        ] {
            let Some(Target::Placed(_, sample)) = p.host.accepted().target(W(3)) else {
                panic!()
            };
            p.step(&[Input::BeginDrag {
                sample,
                moving: false,
                kind,
                grip: (0, 0),
            }])
            .unwrap();
            measure(&mut p, path, label, 1000, |i| Input::Drag {
                id: W(3),
                delta: ((i % 64) - 32, i % 20),
            });
            p.step(&[Input::EndDrag(W(3))]).unwrap();
        }
        let reload = p.binding("Super+Shift+R");
        measure(&mut p, path, "reload", 30, |_| reload.clone());
    }
}

fn runtime(proc: &str) -> (u64, u64) {
    let cpu = std::fs::read_to_string(format!("/proc/{proc}/schedstat")).unwrap();
    let status = std::fs::read_to_string(format!("/proc/{proc}/status")).unwrap();
    let switches = status
        .lines()
        .filter(|s| s.contains("ctxt_switches:"))
        .map(|s| s.split_whitespace().last().unwrap().parse::<u64>().unwrap())
        .sum();
    (
        cpu.split_whitespace().next().unwrap().parse().unwrap(),
        switches,
    )
}

fn measure(p: &mut Pair, path: &str, label: &str, count: i32, event: impl Fn(i32) -> Input) {
    let pid = p.worker.stamp.session.to_string();
    let mut samples = Vec::with_capacity(count as usize);
    // The Rust test harness runs the child policy on a separate thread.
    let child_runtime = || {
        std::fs::read_dir(format!("/proc/{pid}/task"))
            .unwrap()
            .map(|entry| {
                runtime(&format!(
                    "{pid}/task/{}",
                    entry.unwrap().file_name().to_string_lossy()
                ))
            })
            .fold((0, 0), |(cpu, switches), (c, s)| (cpu + c, switches + s))
    };
    let worker = child_runtime();
    let host = runtime("thread-self");
    for i in 0..count {
        p.step(&[event(i)]).unwrap();
        samples.push(p.sample);
    }
    let end = runtime("thread-self");
    let child = child_runtime();
    assert!(child.0 > worker.0);
    println!(
        "cost,{path},{label},{count},{},{},{},{}",
        end.0 - host.0,
        child.0 - worker.0,
        end.1 - host.1,
        child.1 - worker.1
    );
    for i in 0..samples[0].len() {
        samples.sort_unstable_by_key(|s| s[i]);
        let n = samples.len();
        println!(
            "dist,{path},{label},{i},{},{},{},{},{}",
            samples[0][i],
            samples[n / 2][i],
            samples[(n * 95).div_ceil(100) - 1][i],
            samples[(n * 99).div_ceil(100) - 1][i],
            samples[n - 1][i]
        );
    }
}
