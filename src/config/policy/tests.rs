mod floating;
use super::*;
use wadi::desktop::{self, Scrolling};
use wadi_engine::{Change, Direction, Engine, Output, OutputId, Rect, Target, Window};

#[derive(Default)]
struct CountedNative {
    scrolling: Scrolling,
    updates: usize,
    decisions: usize,
}

impl Wm for CountedNative {
    type Command = desktop::Command;
    type Settings = desktop::Settings;
    type Placement = desktop::Placement;
    fn initialize(
        &mut self,
        l: &Live,
        p: &Past,
        s: &Self::Settings,
    ) -> std::result::Result<(), &'static str> {
        self.scrolling.initialize(l, p, s)
    }
    fn update(
        &mut self,
        v: Now<'_, Self::Settings>,
        e: Event<Self::Command, Self::Placement>,
    ) -> std::result::Result<bool, &'static str> {
        self.updates += 1;
        self.scrolling.update(v, e)
    }
    fn decide(
        &mut self,
        v: Now<'_, Self::Settings>,
        out: &mut Decision,
    ) -> std::result::Result<(), &'static str> {
        self.decisions += 1;
        self.scrolling.decide(v, out)
    }
}

fn replay<P: Wm>(mut engine: Engine<P>, counts: impl Fn(&P) -> (usize, usize)) {
    let area = Rect {
        x: 0,
        y: 0,
        width: 800,
        height: 600,
    };
    let output = Output {
        id: OutputId(1),
        area,
        usable: Some(area),
    };
    engine
        .dispatch([
            Event::Change(Change::Connect(output)),
            Event::Change(Change::Open(Window::new(WindowId(1)))),
            Event::Change(Change::Open(Window::new(WindowId(2)))),
        ])
        .unwrap();
    assert_eq!(counts(engine.wm()), (3, 1));
    let accepted = engine.accepted().clone();
    for _ in 0..256 {
        let d = engine.finish().unwrap();
        assert_eq!(d, &accepted);
        for target in d.targets() {
            let Target::Placed(_, slot) = target else {
                panic!("missing slot")
            };
            assert!(slot.frame((slot.width, slot.height)).is_some());
        }
    }
    assert_eq!(counts(engine.wm()), (3, 1));
    assert!(!engine.push(Event::Change(Change::Output(output))).unwrap());
    assert_eq!(counts(engine.wm()), (3, 1));
    for i in 0..64 {
        let dir = if i % 2 == 0 {
            Direction::Left
        } else {
            Direction::Right
        };
        let d = engine.dispatch([Event::Navigate(dir)]).unwrap();
        assert_eq!(d.focus(), Some(WindowId(1 + i % 2)));
    }
    assert_eq!(counts(engine.wm()), (67, 65));
    println!(
        "{}: redraw 0/0, navigate 64/64 updates/decisions",
        std::any::type_name::<P>()
    );
}

/// What a configuration file does with the options of a plugin.
fn settings(policy: &LuaPolicy, table: Table, border: i32) -> Result<Settings> {
    let schema = policy.definition.schema();
    let options = schema::options(schema.id(), schema.fields(), table)?;
    let options = schema.validate(&options).map_err(Error::runtime)?;
    Plugin::settings(policy, &options, border).map_err(Error::runtime)
}

#[test]
fn policy_entries_on_redraw_and_navigation() {
    replay(Engine::<CountedNative>::default(), |p| {
        (p.updates, p.decisions)
    });
    let policy=LuaPolicy::parse(Path::new("count.lua"),r#"
        updates, proposals = 0, 0
        local focus = '2'
        return {
            descriptor={id='count',version=1},
            initialize=function() end,
            update=function(v,e)
                updates=updates+1
                if e.kind=='navigate' then
                    assert(v.previous.focus==focus)
                    focus=e.direction=='left' and '1' or '2'
                end
                return true
            end,
            propose=function(v)
                proposals=proposals+1
                local targets={}
                if proposals==1 then
                    for i,w in ipairs(v.live.windows) do
                        targets[i]={id=w.id,output='1',x=(i-1)*400,y=0,width=400,height=600,border=0}
                    end
                end
                return {targets=targets,focus=focus,active='1'}
            end
        }
    "#).unwrap();
    replay(
        Engine::new(
            policy,
            Settings {
                options: vec![],
                border: 0,
            },
        ),
        |p| {
            let globals = p.lua.globals();
            (
                globals.raw_get("updates").unwrap(),
                globals.raw_get("proposals").unwrap(),
            )
        },
    );
}

#[test]
fn policy_settings_share_validation_and_do_not_expose_config_capabilities() {
    let policy=LuaPolicy::parse(Path::new("schema.lua"),r#"
        assert(not require and not package and not wadi and not io and not os and not loadfile)
        assert(not load and not print and not debug and not dofile and not coroutine)
        return {
            descriptor={id='schema',version=1,fields={
                {name='step',description='step',kind='integer',min=1,max=9,default=3},
                {name='width',description='width',kind='size',default=.5},
                {name='sizes',description='sizes',kind='ratios',default={.2,.4}},
                {name='side',description='side',kind='choice',choices={'left','right'},default='left'},
                {name='group',description='group',kind='group',fields={
                    {name='enabled',description='enable',kind='boolean',default=false}
                }}
            }},
            initialize=function(_,s)
                assert(s.border==2 and s.step==7 and s.sizes[2]==.4 and s.side=='left')
                assert(s.width.pixels==220 and not s.group.enabled)
            end,
            update=function() return false end,
            propose=function() error('empty inventory') end
        }
    "#).unwrap();
    let config = Lua::new();
    let settings = |s: &str| settings(&policy, config.load(s).eval().unwrap(), 2);
    for invalid in [
        "{step=0}",
        "{step=1.0}",
        "{side='up'}",
        "{sizes={.6,.5}}",
        "{group={enabled=1}}",
        "{border=3}",
        "{width=0/0}",
    ] {
        assert!(settings(invalid).is_err(), "{invalid}");
    }
    let options = settings("{step=7,width={pixels=220}}").unwrap();
    Engine::new(policy, options).finish().unwrap();
}

/// Two tags that can be shown together, and whatever `extra` adds.
fn tags(extra: &str) -> Engine<LuaPolicy> {
    let policy = LuaPolicy::parse(
        Path::new("tags.lua"),
        format!(
            r#"
        local shown, seen = {{web=true}}, 0
        return {{
            descriptor={{id='tags',version=1}},
            initialize=function() end,
            update=function(_, e)
                if e.kind ~= 'workspace' then return false end
                assert(e.output == '1')
                local name = ({{'web', 'chat'}})[e.number]
                shown[name] = not shown[name]
                return true
            end,
            propose=function(view)
                seen = seen + 1
                local list = {{
                    {{output='1', number=2, name='chat', shown=shown.chat}},
                    {{output='1', number=1, name='web', shown=shown.web}},
                    {{output='1', number=9}},
                }}
                {extra}
                return {{hide_rest=true, active='1', workspaces=list}}
            end
        }}
    "#
        ),
    )
    .unwrap();
    let options = policy.lua.create_table().unwrap();
    let settings = settings(&policy, options, 2).unwrap();
    let mut engine = Engine::new(policy, settings);
    let area = Rect {
        x: 0,
        y: 0,
        width: 800,
        height: 600,
    };
    let output = Output {
        id: OutputId(1),
        area,
        usable: Some(area),
    };
    engine.push(Event::Change(Change::Connect(output))).unwrap();
    engine
}

#[test]
fn a_lua_policy_reports_workspaces_and_shows_the_chosen_one() {
    let mut engine = tags("");
    let list = |d: &wadi_engine::Accepted| -> Vec<(u32, String, bool)> {
        let spaces = d.groups().iter();
        spaces
            .map(|w| (w.number, w.name.clone(), w.shown))
            .collect()
    };
    let expected = |web, chat| {
        [
            (1, "web".into(), web),
            (2, "chat".into(), chat),
            (9, String::new(), false),
        ]
    };
    assert_eq!(list(engine.finish().unwrap()), expected(true, false));
    // Several at once, as with the tags of dwm.
    let both = engine.dispatch([Event::Workspace(OutputId(1), 2)]);
    assert_eq!(list(both.unwrap()), expected(true, true));
    let one = engine.dispatch([Event::Workspace(OutputId(1), 1)]);
    assert_eq!(list(one.unwrap()), expected(false, true));
}

#[test]
fn a_wrong_workspace_from_lua_is_an_invalid_decision() {
    let said = |extra: &str| {
        let mut engine = tags(extra);
        let trouble = engine.wm().trouble();
        let error = format!("{:?}", engine.finish().unwrap_err());
        let cause = trouble.0.borrow_mut().take();
        assert!(engine.accepted().groups().is_empty());
        format!(
            "{error} {}",
            cause.map(|e| e.to_string()).unwrap_or_default()
        )
    };
    for (extra, expected) in [
        ("list[1].number = 1", "Workspace(OutputId(1), 1)"),
        ("list[1].output = '2'", "Workspace(OutputId(2), 2)"),
        ("list[1].output = 1", "expected canonical decimal u64 ID"),
        ("list[1].number = 0", "number expected"),
        ("list[1].number = 1.5", "number expected"),
        ("list[1].number = 1 << 32", "number expected"),
        ("list[1].name = 3", "expected UTF-8 string"),
        ("list[1].name = 'a\\0b'", "name expected up to 64 bytes"),
        (
            "list[1].name = ('a'):rep(65)",
            "name expected up to 64 bytes",
        ),
        ("list[1].shown = 1", "shown expected boolean"),
        ("list[1].active = true", "unknown field active"),
        ("list[5] = {}", "expected dense policy array"),
        (
            "for i=1, 129 do list[i] = {} end",
            "policy array exceeds limit",
        ),
    ] {
        let error = said(extra);
        assert!(error.contains(expected), "{extra}: {error}");
    }
}

/// A window that the plugin places as the extra code says.
fn able(can: &str, extra: &str) -> LuaPolicy {
    let source = format!(
        r#"
        local heard = {{}}
        return {{
            descriptor={{id='able',version=1{can}}},
            initialize=function() end,
            update=function(v,e)
                heard[#heard+1] = e.kind
                return e.kind ~= 'maximize' or e.on
            end,
            propose=function(v)
                local t = {{id='1',output='1',x=0,y=0,width=100,height=100,border=0}}
                {extra}
                assert(not table.concat(heard, ' '):find('never'))
                return {{targets={{#v.live.windows > 0 and t or nil}},active='1'}}
            end
        }}
    "#
    );
    LuaPolicy::parse(Path::new("able.lua"), source).unwrap()
}

#[test]
fn a_plugin_hears_only_what_it_can_do_and_says_what_it_uses() {
    let run = |can: &str, extra: &str| {
        let policy = able(can, extra);
        let trouble = policy.trouble();
        let settings = Settings {
            options: vec![],
            border: 0,
        };
        let can = policy.definition.schema().abilities();
        let mut engine = Engine::new(policy, settings).with_abilities(can);
        let area = Rect {
            x: 0,
            y: 0,
            width: 100,
            height: 100,
        };
        let output = Output {
            id: OutputId(1),
            area,
            usable: Some(area),
        };
        let first = engine.dispatch([
            Event::Change(Change::Connect(output)),
            Event::Change(Change::Open(Window::new(WindowId(1)))),
        ]);
        let failed = first.is_err();
        let heard = [
            Event::Maximize(WindowId(1), true),
            Event::Maximize(WindowId(2), true),
            Event::Minimize(WindowId(1)),
        ]
        .map(|event| !failed && engine.push(event).unwrap());
        let cause = trouble.0.borrow_mut().take();
        let target = engine.accepted().target(WindowId(1));
        (
            heard,
            target,
            cause.map(|e| e.to_string()).unwrap_or_default(),
        )
    };
    let full = ",can={'maximize'}";
    let (heard, target, error) = run("", "");
    assert_eq!((heard, error), ([false; 3], String::new()));
    assert!(matches!(target, Some(wadi_engine::Target::Placed(_, s)) if !s.maximized));
    let (heard, target, _) = run(full, "t.maximized = true");
    assert_eq!(heard, [true, false, false]);
    assert!(matches!(target, Some(wadi_engine::Target::Placed(_, s)) if s.maximized));
    let away = "t = {id='1',hidden=true,minimized=true}";
    let (heard, target, _) = run(",can={'minimize','maximize'}", away);
    assert_eq!(heard, [true, false, true]);
    assert_eq!(target, Some(wadi_engine::Target::Minimized(WindowId(1))));
    for (can, extra, expected) in [
        (
            "",
            "t.maximized = true",
            "maximized needs can = { \"maximize\" }",
        ),
        (full, away, "minimized needs can = { \"minimize\" }"),
        (full, "t.maximized = 1", "maximized expected boolean"),
        (full, "t.minimized = true", "unknown field minimized"),
    ] {
        let (.., error) = run(can, extra);
        assert!(error.contains(expected), "{extra}: {error}");
    }
    let wrong = "return {descriptor={id='x',version=1,can={'fly'}}}";
    let error = LuaPolicy::parse(Path::new("x.lua"), wrong).err().unwrap();
    assert!(error.to_string().contains("can expected"), "{error}");
}

#[test]
fn a_plugin_accepts_a_drag_and_can_let_go_at_any_time() {
    use wadi_engine::{DragKind, Edges, Slot};
    let policy = LuaPolicy::parse(
        Path::new("drag.lua"),
        r#"
        return {
            descriptor={id='drag',version=1},
            initialize=function() end,
            update=function(v,e)
                if e.kind=='begin_drag' then
                    assert(e.edges.bottom and not e.edges.left and e.moving)
                    assert(e.sample.x==-10 and e.sample.area.x==-10 and e.sample.border==2)
                    return false, e.sample.id, true
                elseif e.kind=='drag' then
                    assert(e.id=='1' and e.dx==-17 and e.dy==1)
                    return false, nil, false
                elseif e.kind=='disconnect' then
                    assert(e.id=='2' and #v.live.outputs==0)
                    return true, nil, false
                end
                return false
            end,
            propose=function(v)
                if #v.live.outputs==0 then return {hide_rest=true} end
                return {targets={{id='1',output='2',x=-10,y=0,width=100,height=200,border=2}},
                        active='2',focus='1'}
            end
        }
    "#,
    )
    .unwrap();
    let mut e = Engine::new(
        policy,
        Settings {
            options: vec![],
            border: 2,
        },
    );
    let area = Rect {
        x: -10,
        y: 0,
        width: 100,
        height: 200,
    };
    let output = Output {
        id: OutputId(2),
        area,
        usable: Some(area),
    };
    let id = WindowId(1);
    e.dispatch([
        Event::Change(Change::Connect(output)),
        Event::Change(Change::Open(Window::new(id))),
    ])
    .unwrap();
    let begin = Event::BeginDrag {
        sample: Slot::new(id, area, area, 2, false).unwrap(),
        moving: true,
        kind: DragKind::Resize(Edges {
            bottom: true,
            ..Edges::default()
        }),
        grip: (0, 0),
    };
    assert_eq!(e.dispatch([begin]).unwrap().grab(), Some(id));
    // The plugin can let go without moving anything.
    let drag = Event::Drag {
        id,
        delta: (-17, 1),
    };
    assert_eq!(e.dispatch([drag]).unwrap().grab(), None);
    assert_eq!(e.dispatch([begin]).unwrap().grab(), Some(id));
    let gone = e.dispatch([Event::Change(Change::Disconnect(output.id))]);
    assert_eq!(gone.unwrap().grab(), None);
    e.dispatch([Event::EndDrag(id)]).unwrap();
}

#[test]
fn snapshot_ids_round_trip_and_keys_ignore_pairs_metamethods() {
    let lua = Lua::new();
    for id in [0, 10, (1 << 53) + 1, 1 << 63, u64::MAX] {
        let event = encode::event(&lua, Event::Focus(WindowId(id)), &[]).unwrap();
        let encoded = event.raw_get::<Value>("id").unwrap();
        assert_eq!(decision::id(encoded).unwrap(), id);
    }
    let table = lua
        .load("return setmetatable({id='3',extra=true},{__pairs=function() error('called') end})")
        .eval::<Table>()
        .unwrap();
    let error = keys(&table, &["id"]).unwrap_err();
    assert!(error.to_string().contains("unknown field extra"));
}

#[test]
fn the_older_name_of_a_size_is_only_for_a_size() {
    use wadi_engine::{
        Size,
        descriptor::{Field, Kind},
    };
    let named = |kind, default| {
        let field = Field {
            name: schema::SIZE.into(),
            description: String::new(),
            kind,
            default,
        };
        schema::names(&[field]).contains(&schema::SIZE_PIXELS)
    };
    assert!(named(Kind::Size, Setting::Size(Size::Ratio(500))));
    let whole = Kind::Integer { min: 1, max: 9 };
    assert!(!named(whole, Setting::Integer(1)));
}
