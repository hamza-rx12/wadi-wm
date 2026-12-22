use wadi::{
    desktop::{Command, Scrolling, scrolling_definition},
    layout::{Direction, WindowId},
    wm::{Change, Engine, Event, Window, descriptor::*},
};

fn distance() -> Field {
    Field {
        name: "distance".into(),
        description: "Logical pixels".into(),
        kind: Kind::Integer { min: 0, max: 50 },
        default: Value::Integer(12),
    }
}

#[test]
fn reject_ambiguous_or_inconsistent_metadata() {
    let define = |version, fields| Definition::<()>::new("local", version, fields, vec![]);
    assert!(define(2, vec![]).is_err());
    assert!(define(1, vec![distance(), distance()]).is_err());
    for bad in [
        Field {
            name: "id".into(),
            ..distance()
        },
        Field {
            name: "border".into(),
            ..distance()
        },
        Field {
            kind: Kind::Integer { min: 4, max: 2 },
            ..distance()
        },
        Field {
            default: Value::Boolean(false),
            ..distance()
        },
        Field {
            default: Value::Integer(-1),
            ..distance()
        },
        Field {
            kind: Kind::Choice(vec!["a".into(), "a".into()]),
            default: Value::Choice("a".into()),
            ..distance()
        },
    ] {
        assert!(define(1, vec![bad]).is_err());
    }
    for name in ["raise", "focus_left", "stop", "Wrong"] {
        assert!(
            Definition::new(
                "local",
                1,
                vec![],
                vec![("raise".into(), ()), (name.into(), ())]
            )
            .is_err()
        );
    }
    let def = define(1, vec![]).unwrap();
    assert!(lookup(&[def.schema(), def.schema()], "local").is_err());
    assert!(
        lookup(&[def.schema()], "unknown")
            .unwrap_err()
            .contains("local")
    );
}

#[test]
fn validate_nested_fields_and_defaults_without_any_policy() {
    let def = Definition::<()>::new(
        "demo",
        1,
        vec![Field {
            name: "edges".into(),
            description: "Edge settings".into(),
            kind: Kind::Group(vec![distance()]),
            default: Value::Group(vec![]),
        }],
        vec![],
    )
    .unwrap();
    let input =
        |name: &str, value| vec![("edges".into(), Value::Group(vec![(name.into(), value)]))];
    let schema = def.schema();
    assert_eq!(
        schema.validate(&[]).unwrap(),
        input("distance", Value::Integer(12))
    );
    for (name, value) in [
        ("distnace", Value::Integer(0)),
        ("distance", Value::Boolean(false)),
        ("distance", Value::Integer(51)),
    ] {
        let error = schema.validate(&input(name, value)).unwrap_err();
        assert!(
            error.contains(&format!("demo.edges.{name}")) && error.contains("distance"),
            "{error}"
        );
    }
    assert!(
        schema
            .validate(&[("edges".into(), Value::Integer(1))])
            .is_err()
    );
}

#[test]
fn resolved_actions_outlive_the_catalog() {
    let empty = Definition::<()>::new("empty", 1, vec![], vec![]).unwrap();
    assert!(empty.resolve("stack_left", Source::Explicit).is_err());
    assert_eq!(
        empty.resolve("stack_left", Source::Inherited).unwrap(),
        None
    );
    assert_eq!(
        empty.resolve("focus_right", Source::Explicit).unwrap(),
        Some(Binding::Navigate(Direction::Right))
    );
    let def = scrolling_definition().unwrap();
    let Some(Binding::Command(command)) = def.resolve("toggle_floating", Source::Explicit).unwrap()
    else {
        panic!()
    };
    assert_eq!(command, Command::ToggleFloating);
    drop(def);
    let mut engine = Engine::<Scrolling>::default();
    engine
        .dispatch([
            Event::Change(Change::Open(Window::new(WindowId(1)))),
            Event::Command(command),
        ])
        .unwrap();
}
