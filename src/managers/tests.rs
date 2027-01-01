use super::*;
use crate::{
    config::Config,
    input::{Action as KeyAction, Key},
};
use std::{
    fs,
    os::unix::fs::DirBuilderExt,
    path::PathBuf,
    process::Command as Process,
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, Instant},
};
use wadi_engine::{
    Change, Decision, Direction, Invalid, Live, Now, Output, OutputId, Past, Rect, Size, Slot,
    Target, Window, WindowId,
    descriptor::{Argument, Takes},
};

/// What a configuration chose, with its type.
pub(crate) fn unpack<W: Plugin>(chosen: Box<dyn Chosen>) -> (W, W::Settings) {
    let chosen: Box<dyn Any> = chosen;
    let Ok(ready) = chosen.downcast::<Ready<W>>() else {
        panic!("another window manager")
    };
    (ready.prepared.wm, ready.settings)
}

pub(crate) fn action(wm: &str, name: &str, argument: Option<Argument>) -> KeyAction {
    let wm = load(wm).unwrap();
    let mut all = actions(wm.schema());
    let (_, command) = all.find(|(action, _)| action.name == name).unwrap();
    KeyAction::Wm(WmAction {
        argument,
        ..command
    })
}

fn start(config: &mut Config) -> Box<dyn Running> {
    config.take_wm().start()
}

/// What the compositor does for a reload.
fn reload(
    active: &mut Box<dyn Running>,
    config: &mut Config,
    mut next: Config,
) -> Result<bool, Error> {
    let changed = next.take_wm().replace(active)?;
    *config = next;
    Ok(changed)
}

fn engine<W: Plugin>(active: &dyn Running) -> Option<&Engine<W>> {
    let active: &dyn Any = active;
    Some(&active.downcast_ref::<Started<W>>()?.engine)
}

/// The only action of the plugins below.
fn test() -> WmAction {
    WmAction {
        wm: "tiny".into(),
        place: 0,
        argument: None,
        repeats: false,
    }
}

struct Profile(PathBuf);

impl Profile {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = loop {
            let dir = std::env::temp_dir().join(format!(
                "wadi-lua-wm-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::DirBuilder::new().mode(0o700).create(&dir) {
                Ok(()) => break dir,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("could not create test profile directory: {e}"),
            }
        };
        fs::write(
            dir.join("init.lua"),
            "local w=require('wadi'); w.use(w.lua('policy.lua')); w.bind('Super+T',w.action('test'))",
        )
        .unwrap();
        Self(dir)
    }

    fn load(&self, code: &str) -> Config {
        fs::write(self.0.join("policy.lua"), code).unwrap();
        Config::load(Some(&self.0.join("init.lua"))).unwrap()
    }
}

impl Drop for Profile {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const AREA: Rect = Rect {
    x: 0,
    y: 0,
    width: 800,
    height: 600,
};
const OUTPUT: Output = Output {
    id: OutputId(u64::MAX),
    area: AREA,
    usable: Some(AREA),
};
const FIRST: WindowId = WindowId(u64::MAX - 1);
const SECOND: WindowId = WindowId(u64::MAX);

#[derive(Default)]
struct Probe(Vec<&'static str>);

impl Wm for Probe {
    type Command = WmAction;
    type Placement = Placement;
    type Settings = ();

    fn initialize(&mut self, live: &Live, _: &Past, _: &()) -> Result<(), &'static str> {
        assert!(live.windows().is_empty() && live.outputs().is_empty());
        self.0.push("initialize");
        Ok(())
    }

    fn update(
        &mut self,
        now: Now<'_, ()>,
        event: Event<WmAction, Placement>,
    ) -> Result<bool, &'static str> {
        self.0.push(match event {
            Event::Change(Change::Connect(o)) => {
                assert_eq!(o, OUTPUT);
                assert_eq!(now.live.outputs(), &[OUTPUT]);
                "connect"
            }
            Event::OpenWith(w, _) => {
                assert_eq!(now.live.windows().last(), Some(&w));
                assert_eq!(now.old_window, None);
                "open"
            }
            Event::Change(Change::Update(w)) => {
                assert_eq!(now.old_window, Some(Window::new(SECOND)));
                assert_eq!(now.live.window(SECOND), Some(&w));
                assert_eq!(w.parent, Some(FIRST));
                assert_eq!(w.hints.min_width, 17);
                "update"
            }
            Event::Change(Change::Output(o)) => {
                assert_eq!(now.live.outputs(), &[o]);
                "output"
            }
            Event::Focus(id) => {
                assert_eq!(id, FIRST);
                "focus"
            }
            Event::Navigate(Direction::Left) => "navigate",
            Event::Change(Change::Close(id)) => {
                assert_eq!(id, FIRST);
                assert_eq!(now.old_window, Some(Window::new(FIRST)));
                assert!(now.live.window(FIRST).is_none());
                "close"
            }
            Event::Command(action) if action == test() => "command",
            _ => panic!("unexpected semantic event"),
        });
        assert_eq!(now.dirty, self.0.len() > 2);
        Ok(true)
    }

    fn decide(&mut self, now: Now<'_, ()>, out: &mut Decision) -> Result<(), &'static str> {
        assert_eq!(
            self.0,
            [
                "initialize",
                "connect",
                "open",
                "open",
                "update",
                "output",
                "output",
                "focus",
                "navigate",
                "close",
                "command"
            ]
        );
        assert!(now.dirty);
        out.target(Target::Placed(
            OUTPUT.id,
            Slot::new(SECOND, AREA, AREA, 0, false).unwrap(),
        ));
        out.restack(&[SECOND]);
        out.active = Some(OUTPUT.id);
        out.focus = Some(SECOND);
        Ok(())
    }
}

#[test]
fn lua_matches_rust_semantic_batch_and_keeps_full_width_ids() {
    let profile = Profile::new();
    let mut config = profile.load(r#"
        local first, second = '18446744073709551614', '18446744073709551615'
        local seen = {}
        return {
            descriptor = {id='tiny', version=1, actions={'test'}},
            initialize = function(live, settings)
                assert(#live.windows == 0 and #live.outputs == 0)
                assert(type(settings) == 'table')
                seen[1] = 'initialize'
            end,
            update = function(view, e)
                local w, o = view.live.windows, view.live.outputs
                seen[#seen + 1] = e.kind
                assert(view.dirty == (#seen > 2))
                if e.kind == 'connect' then
                    assert(e.output.id == second and o[1].id == second)
                    assert(o[1].area.width == 800 and o[1].usable.height == 600)
                    o[1].area.width = 9
                elseif e.kind == 'open' then
                    assert(e.window.id == (#w == 1 and first or second))
                    assert(w[#w].id == e.window.id and view.old_window == nil)
                    assert(o[1].area.width == 800)
                    w[#w].id = '0'
                elseif e.kind == 'update' then
                    assert(e.window.id == second and view.old_window.id == second)
                    assert(e.window.parent == first and view.old_window.parent == nil)
                    assert(e.window.hints.min_width == 17)
                elseif e.kind == 'output' then
                    local height = seen[#seen - 1] == 'update' and 500 or 600
                    assert(e.output.usable.height == height and o[1].usable.height == height)
                elseif e.kind == 'focus' then
                    assert(e.id == first)
                elseif e.kind == 'navigate' then
                    assert(e.direction == 'left')
                elseif e.kind == 'close' then
                    assert(e.id == first and view.old_window.id == first)
                    assert(#w == 1 and w[1].id == second)
                elseif e.kind == 'command' then
                    assert(e.name == 'test')
                end
                return true
            end,
            propose = function(view)
                assert(view.dirty)
                assert(table.concat(seen, ' ') == 'initialize connect open open update output output focus navigate close command')
                assert(view.previous.targets[1].id == second and view.previous.targets[1].hidden)
                return {targets={{id=second,output=second,x=0,y=0,width=800,height=600,border=0,floating=false}},
                        stack={second}, active=second, focus=second}
            end,
        }
    "#);
    let key = Key::parse("Super+T").unwrap();
    let KeyAction::Wm(command) = config.keys[&key].clone() else {
        panic!("expected a direct Lua policy binding");
    };
    let mut lua = start(&mut config);
    let mut rust = Engine::new(Probe::default(), ());
    let mut updated = Window::new(SECOND);
    updated.parent = Some(FIRST);
    updated.hints.min_width = 17;
    let changed = Output {
        usable: Some(Rect {
            height: 500,
            ..AREA
        }),
        ..OUTPUT
    };
    let events = || {
        [
            Event::Change(Change::Connect(OUTPUT)),
            Event::OpenWith(Window::new(FIRST), Placement::default()),
            Event::OpenWith(Window::new(SECOND), Placement::default()),
            Event::Change(Change::Update(updated)),
            Event::Change(Change::Update(updated)),
            Event::Change(Change::Output(changed)),
            Event::Change(Change::Output(changed)),
            Event::Change(Change::Output(OUTPUT)),
            Event::Focus(FIRST),
            Event::Navigate(Direction::Left),
            Event::Change(Change::Close(FIRST)),
            Event::Command(command.clone()),
        ]
    };
    for event in events() {
        lua.push(event).unwrap();
    }
    assert_eq!(lua.finish().unwrap(), rust.dispatch(events()).unwrap());
}

fn policy(propose: &str, on_command: &str) -> String {
    format!(
        "local changed = false
        return {{
            descriptor = {{id='tiny',version=1,actions={{'test'}}}},
            initialize = function() end,
            update = function(_, e)
                if e.kind == 'command' then {on_command}; changed = true end
                return true
            end,
            propose = function(view)
                local id = view.live.windows[1].id
                local output = view.live.outputs[1].id
                if changed then {propose} end
                return {{targets={{{{id=id,output=output,x=0,y=0,width=800,height=600,border=0}}}},
                        focus=id, active=output, hide_rest=true}}
            end,
        }}"
    )
}

#[test]
fn lua_rejects_invalid_proposals_atomically() {
    let profile = Profile::new();
    for (invalid, expected) in [
        ("return false", None),
        ("return {targets={{id=1,hidden=true}}}", None),
        ("return {targets={{id='01',hidden=true}}}", None),
        (
            "return {targets={{id='18446744073709551616',hidden=true}}}",
            None,
        ),
        (
            "return {targets={{id='1',hidden=true}}}",
            Some(Invalid::Window(WindowId(1))),
        ),
        (
            "return {targets={{id=id,hidden=true}, {id=id,hidden=true}}}",
            Some(Invalid::Duplicate(FIRST)),
        ),
        (
            "return {targets={{id=id,hidden=true}, {id=id,hidden=true}, {id=id,hidden=true}}}",
            None,
        ),
        ("return {targets={[2]={id=id,hidden=true}}}", None),
        ("return {stack={id,id}}", Some(Invalid::Stack)),
        ("return {stack={id}}", Some(Invalid::Stack)),
        (
            "return {targets={{id=id,output=output,x=2147483648,y=0,width=1,height=1,border=0}}}",
            None,
        ),
        (
            "return {targets={{id=id,output=output,x=0.5,y=0,width=1,height=1,border=0}}}",
            None,
        ),
        (
            "return {targets={{id=id,output=output,x=2147483647,y=0,width=1,height=1,border=0}}}",
            None,
        ),
    ] {
        let mut config = profile.load(&policy(invalid, ""));
        let mut active = start(&mut config);
        populate(&mut active);
        let accepted = active.finish().unwrap().clone();
        assert_eq!(accepted.focus(), Some(FIRST));
        active.push(Event::Command(test())).unwrap();
        let error = active.finish().unwrap_err();
        if let Some(expected) = expected {
            assert_eq!(error, Error::Invalid(expected), "{invalid}");
        } else {
            assert!(matches!(error, Error::Policy(_)), "{invalid}: {error:?}");
        }
        assert!(active.failed(), "{invalid}");
        assert_eq!(&accepted, active.accepted(), "{invalid}");
    }
}

fn populate(active: &mut Box<dyn Running>) {
    active.push(Event::Change(Change::Connect(OUTPUT))).unwrap();
    for id in [FIRST, SECOND] {
        active
            .push(Event::Change(Change::Open(Window::new(id))))
            .unwrap();
    }
}

#[test]
fn lua_faults_are_bounded_and_keep_inventory_recoverable() {
    const CASE: &str = "WADI_TEST_LUA_POLICY_FAULT";
    if let Ok(index) = std::env::var(CASE) {
        let fault = [
            "error('deliberate policy failure')",
            "while true do pcall(function() while true do end end) end",
            "local keep = {}; for i = 1, 64 do keep[i] = string.rep('x', 1024 * 1024) end",
        ][index.parse::<usize>().unwrap()];
        let profile = Profile::new();
        let mut config = profile.load(&policy("return {hide_rest=true}", fault));
        let mut active = start(&mut config);
        populate(&mut active);
        active.finish().unwrap();
        assert!(active.push(Event::Command(test())).is_err());
        assert!(active.failed());
        assert_eq!(
            active.push(Event::Change(Change::Close(FIRST))),
            Err(Error::Failed)
        );
        // The list of windows outlives the policy.
        assert_eq!(active.live().windows(), &[Window::new(SECOND)]);

        let mut native_config = Config::default();
        let mut native = start(&mut native_config);
        populate(&mut native);
        let accepted = native.finish().unwrap().clone();
        let bindings = native_config.keys.clone();
        let next = profile.load(&policy(fault, "").replace("if changed then", "if true then"));
        assert!(reload(&mut native, &mut native_config, next).is_err());
        assert_eq!(native.accepted(), &accepted);
        assert!(engine::<Scrolling>(&*native).is_some());
        assert_eq!(native_config.keys, bindings);
        return;
    }

    for index in 0..3 {
        let mut child = Process::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "managers::tests::lua_faults_are_bounded_and_keep_inventory_recoverable",
            ])
            .env_clear()
            .env(CASE, index.to_string())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                child.wait().unwrap();
                panic!("Lua policy fault case {index} timed out");
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        assert!(status.success(), "Lua policy fault case {index}: {status}");
    }
}

#[test]
fn a_change_of_one_window_keeps_the_focus_of_a_plugin() {
    let profile = Profile::new();
    let mut config = profile.load(&policy("", ""));
    let mut active = start(&mut config);
    populate(&mut active);
    assert_eq!(active.finish().unwrap().focus(), Some(FIRST));
    let mut updated = Window::new(FIRST);
    updated.hints.min_height = 16;
    active.push(Event::Change(Change::Update(updated))).unwrap();
    assert!(active.dirty());
    assert_eq!(active.finish().unwrap().focus(), Some(FIRST));
}

#[test]
fn settings_trial_cannot_mutate_running_lua_state() {
    let profile = Profile::new();
    let source = r#"
        local state = {}
        return {
            state=state, descriptor={id='tiny',version=1,actions={'test'}},
            initialize=function(_,s)
                if s.border == 5 then state.x=77; error('reject changed settings') end
                state.x=state.x or 0
            end,
            update=function(_,e)
                if e.kind=='command' then state.x=state.x+1 end
                return true
            end,
            propose=function(v)
                local id=v.live.windows[1].id
                return {hide_rest=true, targets={{id=id, output=v.live.outputs[1].id,
                    x=state.x,y=0,width=40,height=40,border=v.settings.border}}}
            end
        }
    "#;
    let mut config = profile.load(source);
    let mut active = start(&mut config);
    populate(&mut active);
    let move_window = |active: &mut Box<dyn Running>, x| {
        active.push(Event::Command(test())).unwrap();
        let Some(Target::Placed(_, slot)) = active.finish().unwrap().target(FIRST) else {
            panic!()
        };
        assert_eq!(slot.local_rect().unwrap().x, x);
    };
    move_window(&mut active, 1);
    let accepted = active.accepted().clone();
    let keys = config.keys.clone();
    let candidate = |border| {
        fs::write(
            profile.0.join("init.lua"),
            format!(
                "local w=require('wadi'); w.use(w.lua('policy.lua')); w.layout{{border={border}}}"
            ),
        )
        .unwrap();
        profile.load(source)
    };
    assert!(reload(&mut active, &mut config, candidate(5)).is_err());
    assert_eq!(config.keys, keys);
    assert_eq!(active.accepted(), &accepted);
    move_window(&mut active, 2);
    assert!(reload(&mut active, &mut config, candidate(3)).unwrap());
    move_window(&mut active, 3);
    assert!(!reload(&mut active, &mut config, candidate(3)).unwrap());
    move_window(&mut active, 4);
}

#[test]
fn homes_of_a_plugin_are_checked_and_a_mistake_costs_only_them() {
    let profile = Profile::new();
    let (one, two) = (FIRST.0, SECOND.0);
    let output = OUTPUT.id.0;
    let home = |id, number: &str| format!("['{id}']={{output='{output}',number={number}}}");
    let good = format!("return {{{}, {}}}", home(one, "3"), home(two, "9"));
    for (body, expected) in [
        (good.clone(), [Some(3), Some(9)]),
        (format!("return {{{}}}", home(two, "9")), [Some(1), Some(9)]),
        // Not live, so it does not count.
        (
            format!(
                "return {{['7']={{output='{output}',number=2}}, {}}}",
                home(two, "9")
            ),
            [Some(1), Some(9)],
        ),
        (
            good.replace(&format!("output='{output}'"), "output='5'"),
            [Some(3), Some(9)],
        ),
        ("return {}".into(), [Some(1), Some(1)]),
        ("return nil".into(), [Some(1), Some(1)]),
        ("error('no')".into(), [Some(1), Some(1)]),
        ("while true do end".into(), [Some(1), Some(1)]),
        (format!("return {{{}}}", home(two, "0")), [Some(1), Some(1)]),
        (
            format!("return {{{}}}", home(two, "1.5")),
            [Some(1), Some(1)],
        ),
        (format!("return {{[{}]={{}}}}", 1), [Some(1), Some(1)]),
        (
            format!("return {{['{two}']={{output='{output}',number=2,x=1}}}}"),
            [Some(1), Some(1)],
        ),
    ] {
        let source = policy("", "").replace(
            "propose =",
            &format!("homes = function() {body} end, propose ="),
        );
        let mut config = profile.load(&source);
        let mut active = start(&mut config);
        populate(&mut active);
        active.finish().unwrap();
        reload(&mut active, &mut config, Config::default()).unwrap();
        let wm = engine::<Scrolling>(&*active).unwrap();
        let homes = wm.wm().homes();
        let number = |id| homes.iter().find(|h| h.window == id).map(|h| h.number);
        assert_eq!([number(FIRST), number(SECOND)], expected, "{body}");
        assert!(!active.failed());
        assert_eq!(active.accepted().focus(), Some(FIRST), "{body}");
    }
}

#[test]
fn a_plugin_finds_the_workspaces_of_the_one_before() {
    let profile = Profile::new();
    let mut config = Config::default();
    let mut active = start(&mut config);
    populate(&mut active);
    let KeyAction::Wm(go) = action("scrolling", "move_to_workspace", Some(Argument::Number(4)))
    else {
        panic!()
    };
    active.push(Event::Command(go)).unwrap();
    active.finish().unwrap();
    let check = format!(
        "initialize = function(_, _, past)
            local o = '{}'
            assert(past.active == o and past.shown[o] == 4)
            local a, b = past.homes['{}'], past.homes['{}']
            assert(a.output == o and a.number == 1 and b.output == o and b.number == 4)
        end,",
        OUTPUT.id.0, FIRST.0, SECOND.0
    );
    let source = policy("", "").replace("initialize = function() end,", &check);
    reload(&mut active, &mut config, profile.load(&source)).unwrap();
    // It has none itself, and passes on what it found.
    reload(&mut active, &mut config, Config::default()).unwrap();
    let wm = engine::<Scrolling>(&*active).unwrap();
    let shown = wm.accepted().groups().iter().find(|g| g.shown).unwrap();
    assert_eq!(shown.number, 1, "the plugin focused the first window");
    let numbers: Vec<_> = wm.wm().homes().iter().map(|h| h.number).collect();
    assert_eq!(numbers, [1, 4]);
}

#[test]
fn new_settings_of_a_plugin_with_state_keep_what_it_passes_on() {
    let profile = Profile::new();
    let mut config = Config::default();
    let mut active = start(&mut config);
    populate(&mut active);
    let KeyAction::Wm(go) = action("scrolling", "move_to_workspace", Some(Argument::Number(4)))
    else {
        panic!()
    };
    active.push(Event::Command(go)).unwrap();
    active.finish().unwrap();
    let source = policy("", "").replace("descriptor =", "state = {}, descriptor =");
    for border in [2, 3] {
        let init = format!(
            "local w=require('wadi'); w.use(w.lua('policy.lua')); w.layout{{border={border}}}"
        );
        fs::write(profile.0.join("init.lua"), init).unwrap();
        assert!(reload(&mut active, &mut config, profile.load(&source)).unwrap());
    }
    reload(&mut active, &mut config, Config::default()).unwrap();
    let wm = engine::<Scrolling>(&*active).unwrap();
    let numbers: Vec<_> = wm.wm().homes().iter().map(|h| h.number).collect();
    assert_eq!(numbers, [1, 4]);
}

#[test]
fn every_window_manager_of_the_program_loads_and_starts() {
    let ids: Vec<_> = names().collect();
    assert_eq!(ids[..2], ["scrolling", "floating_rust"]);
    assert_eq!(ids.contains(&"canvas"), cfg!(feature = "nested-fixture"));
    assert!(!built_in("floating"), "a file");
    assert!(load("floating").is_none());
    for id in ids {
        let wm = load(id).unwrap();
        assert_eq!(wm.schema().id(), id);
        // Only the standard one has rules for now.
        assert_eq!(wm.uses_rules(), id == "scrolling");
        let mut active = wm.choose(&[], 2).unwrap().start();
        populate(&mut active);
        assert_eq!(active.finish().unwrap().focus(), Some(SECOND), "{id}");
    }
    // Without a configuration, the standard one has its own border.
    let mut config = Config::default();
    let (_, settings) = unpack::<Scrolling>(config.take_wm());
    assert_eq!(settings, Default::default());
}

#[test]
fn an_action_runs_only_in_its_own_window_manager() {
    let plugins = std::path::absolute("share/wadi/plugins").unwrap();
    let profile = Profile::new();
    std::os::unix::fs::symlink(plugins, profile.0.join("plugins")).unwrap();
    let init = profile.0.join("init.lua");
    let all = |id: &str| {
        let wm = load(id).unwrap();
        let all: Vec<_> = actions(wm.schema()).map(|(_, command)| command).collect();
        all
    };
    for (name, strangers) in [
        ("scrolling", all("floating_rust")),
        ("floating_rust", all("scrolling")),
        ("floating", all("floating_rust")),
    ] {
        let source = format!("local w=require('wadi') w.use(w.plugin('{name}'))");
        fs::write(&init, source).unwrap();
        let mut active = start(&mut Config::load(Some(&init)).unwrap());
        populate(&mut active);
        let before = active.finish().unwrap().clone();
        assert!(strangers.len() > 20);
        for action in strangers {
            let place = action.place;
            for argument in [None, Some(Argument::Number(3))] {
                let action = WmAction {
                    argument,
                    ..action.clone()
                };
                assert!(!active.push(Event::Command(action)).unwrap());
            }
            assert_eq!(active.finish().unwrap(), &before, "{name}, place {place}");
        }
        // Without an argument that it needs, its own does nothing either.
        if name == "scrolling" {
            for (action, command) in actions(load(name).unwrap().schema()) {
                let wrong = match action.takes {
                    Takes::Nothing => Some(Argument::Number(3)),
                    _ => None,
                };
                let command = WmAction {
                    argument: wrong,
                    ..command
                };
                assert!(!active.push(Event::Command(command)).unwrap());
            }
            let KeyAction::Wm(go) = action(name, "workspace", Some(Argument::Number(3))) else {
                panic!()
            };
            assert!(active.push(Event::Command(go)).unwrap());
        }
    }
}

#[test]
fn a_placement_rule_reaches_the_standard_one_and_no_other() {
    let placement = Placement {
        floating: Some(true),
        width: Some(Size::Pixels(300)),
        ..Placement::default()
    };
    for id in ["scrolling", "floating_rust"] {
        let mut active = load(id).unwrap().choose(&[], 2).unwrap().start();
        active.push(Event::Change(Change::Connect(OUTPUT))).unwrap();
        let open = Event::OpenWith(Window::new(FIRST), placement);
        active.push(open).unwrap();
        let Some(Target::Placed(_, slot)) = active.finish().unwrap().target(FIRST) else {
            panic!()
        };
        assert!(slot.raised, "{id}");
        let width = slot.local_rect().unwrap().width;
        assert_eq!(width == 300, id == "scrolling", "{id}: {width}");
    }
}

#[test]
fn a_changed_gap_keeps_columns_and_sizes() {
    let mut config = Config::default();
    let mut active = start(&mut config);
    active.push(Event::Change(Change::Connect(OUTPUT))).unwrap();
    for id in 1..=3 {
        let window = Window::new(WindowId(id));
        active.push(Event::Change(Change::Open(window))).unwrap();
    }
    let width = Argument::Size(Size::Pixels(300));
    for (name, argument) in [("stack_left", None), ("column_width", Some(width))] {
        let KeyAction::Wm(command) = action("scrolling", name, argument) else {
            panic!()
        };
        assert!(active.push(Event::Command(command)).unwrap());
    }
    let places = |active: &mut Box<dyn Running>| {
        let decision = active.finish().unwrap();
        [1, 2, 3].map(|id| match decision.target(WindowId(id)) {
            Some(Target::Placed(_, slot)) => {
                let r = slot.local_rect().unwrap();
                (r.x, r.y, r.width, r.height)
            }
            other => panic!("{other:?}"),
        })
    };
    let before = places(&mut active);
    // The last two share a column of the chosen width.
    assert_eq!((before[1].0, before[1].2), (before[2].0, 300));
    assert!(before[1].1 < before[2].1);
    let init = Profile::new();
    let init = init.0.join("init.lua");
    fs::write(&init, "require('wadi').layout{gaps=40}").unwrap();
    let next = Config::load(Some(&init)).unwrap();
    assert!(reload(&mut active, &mut config, next).unwrap());
    let after = places(&mut active);
    assert_eq!((after[1].0, after[1].2), (after[2].0, 300));
    assert_eq!(after[2].1 - after[1].1 - after[1].3, 40);
    // The same settings again change nothing.
    let next = Config::load(Some(&init)).unwrap();
    assert!(!reload(&mut active, &mut config, next).unwrap());
    assert_eq!(places(&mut active), after);
}

#[test]
fn saved_state_returns_only_to_the_window_manager_that_wrote_it() {
    let started = |id: &str| load(id).unwrap().choose(&[], 2).unwrap().start();
    let copy = |from: &dyn Running| {
        let mut inventory = Inventory::default();
        for &o in from.live().outputs() {
            inventory.apply(Change::Connect(o)).unwrap();
        }
        for &w in from.live().windows() {
            inventory.apply(Change::Open(w)).unwrap();
        }
        inventory
    };
    for id in ["scrolling", "floating_rust"] {
        let mut active = started(id);
        populate(&mut active);
        let accepted = active.finish().unwrap().clone();
        let mut state = Vec::new();
        assert!(active.save(&mut state));
        let mut same = started(id);
        same.restore(copy(&*active), &state).unwrap();
        assert_eq!(same.accepted().targets(), accepted.targets());
        let other = ["floating_rust", "scrolling"][usize::from(id != "scrolling")];
        let error = started(other).restore(copy(&*active), &state).unwrap_err();
        assert!(error.contains("another window manager"), "{error}");
        // The byte after the ID is the version of its definition.
        state[1 + id.len()] += 1;
        assert!(started(id).restore(copy(&*active), &state).is_err());
    }
}

#[test]
fn a_window_manager_can_still_maximize_after_new_settings_and_a_switch() {
    let profile = Profile::new();
    let plugins = std::path::absolute("share/wadi/plugins").unwrap();
    std::os::unix::fs::symlink(plugins, profile.0.join("plugins")).unwrap();
    let init = profile.0.join("init.lua");
    let mut config = Config::default();
    let mut active = start(&mut config);
    populate(&mut active);
    active.finish().unwrap();
    for name in ["floating", "floating_rust"] {
        for border in [3, 4] {
            let source = format!(
                "local w=require('wadi') w.use(w.plugin('{name}')) w.layout{{border={border}}}"
            );
            fs::write(&init, source).unwrap();
            let next = Config::load(Some(&init)).unwrap();
            assert!(reload(&mut active, &mut config, next).unwrap());
            active.push(Event::Maximize(FIRST, false)).unwrap();
            active.push(Event::Maximize(FIRST, true)).unwrap();
            let Some(Target::Placed(_, slot)) = active.finish().unwrap().target(FIRST) else {
                panic!("hidden window")
            };
            assert!(slot.maximized, "{name}, border {border}");
            active.push(Event::Maximize(FIRST, false)).unwrap();
            active.finish().unwrap();
        }
    }
}

#[test]
fn an_empty_workspace_has_no_window_for_the_next_shortcut() {
    let profile = Profile::new();
    let plugins = std::path::absolute("share/wadi/plugins").unwrap();
    std::os::unix::fs::symlink(plugins, profile.0.join("plugins")).unwrap();
    fs::write(
        profile.0.join("init.lua"),
        "local w=require('wadi') w.use(w.plugin('floating')) w.bind('Super+T',w.action('workspace_3'))",
    )
    .unwrap();
    let mut config = Config::load(Some(&profile.0.join("init.lua"))).unwrap();
    let key = Key {
        symbol: b't'.into(),
        logo: true,
        ..Key::default()
    };
    let KeyAction::Wm(go) = config.keys[&key].clone() else {
        panic!("no shortcut for workspace 3")
    };
    let mut active = start(&mut config);
    for event in [
        Event::Change(Change::Connect(OUTPUT)),
        Event::Change(Change::Open(Window::new(FIRST))),
    ] {
        active.push(event).unwrap();
    }
    assert_eq!(active.finish().unwrap().focus(), Some(FIRST));
    active.push(Event::Command(go)).unwrap();
    assert_eq!(active.finish().unwrap().focus(), None);
}

/// Each shortcut costs one update and one decision, and a frame costs neither.
#[cfg(feature = "nested-fixture")]
#[test]
fn every_window_manager_answers_a_shortcut_once_and_a_frame_never() {
    use crate::config::policy::LUA_CALLS;
    use Direction::{Left, Right};

    for name in ["scrolling", "floating_rust", "floating"] {
        let mut config = match name {
            "scrolling" => Config::default(),
            _ => {
                let file = format!("examples/{}.lua", name.replace('_', "-"));
                Config::load(Some(file.as_ref())).unwrap()
            }
        };
        let mut active = start(&mut config);
        active.push(Event::Change(Change::Connect(OUTPUT))).unwrap();
        for n in 1..=3 {
            let window = Window::new(WindowId(n));
            active
                .push(Event::OpenWith(window, Placement::default()))
                .unwrap();
        }
        active.finish().unwrap();
        let floats = name != "scrolling";
        let lua = name == "floating";
        assert_eq!(!built_in(active.schema().id()), lua);
        let before = LUA_CALLS.get();
        for (direction, focus, stack, scrolled) in [
            (Left, 2, [1, 3, 2], 1),
            (Left, 1, [3, 2, 1], 0),
            (Right, 2, [3, 1, 2], 0),
            (Right, 3, [1, 2, 3], 1),
        ] {
            let calls = LUA_CALLS.get();
            let old = active.accepted().targets().as_ptr();
            active.push(Event::Navigate(direction)).unwrap();
            assert!(active.dirty());
            let decision = active.finish().unwrap();
            assert_ne!(decision.targets().as_ptr(), old);
            assert_eq!(decision.active(), Some(OUTPUT.id));
            assert_eq!(decision.focus(), Some(WindowId(focus)));
            assert_eq!(decision.stack(), stack.map(WindowId));
            for (i, target) in (0..).zip(decision.targets()) {
                let Target::Placed(_, slot) = target else {
                    panic!("{target:?}")
                };
                let expected = if floats {
                    let pos = 40 * (i + 1);
                    (pos, pos, AREA.width * 6 / 10, AREA.height * 7 / 10)
                } else {
                    (10 + (i - scrolled) * 395, 10, 385, 580)
                };
                let r = slot.local_rect().unwrap();
                assert_eq!((r.x, r.y, r.width, r.height), expected, "{name}");
                assert_eq!((slot.border, slot.raised), (2, floats));
            }
            assert_eq!(LUA_CALLS.get() - calls, if lua { 2 } else { 0 });
        }
        let old = active.accepted().targets().as_ptr();
        for _ in 0..256 {
            assert!(!active.dirty());
            assert_eq!(active.finish().unwrap().targets().as_ptr(), old);
        }
        assert_eq!(LUA_CALLS.get() - before, if lua { 8 } else { 0 });
    }
}
