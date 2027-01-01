use super::{Axis, Command, OutputAction::*, Settings, WorkspaceStep};
use wadi_engine::{
    Direction::*,
    descriptor::{Definition, Field, Kind, Make, Value},
};

fn fields() -> Vec<Field> {
    let defaults = Settings::default();
    let layout = defaults.layout;
    let pixels = |name: &str, description: &str, value| Field {
        name: name.into(),
        description: description.into(),
        kind: Kind::Integer { min: 0, max: 4096 },
        default: Value::Integer(i64::from(value)),
    };
    vec![
        pixels("gaps", "Space between tiles in logical pixels", layout.gap),
        pixels(
            "margin",
            "Space around the strip in logical pixels",
            layout.margin,
        ),
        Field {
            name: "center_focused_column".into(),
            description: "Center the selected column".into(),
            kind: Kind::Boolean,
            default: Value::Boolean(layout.center),
        },
        Field {
            name: "default_column_width".into(),
            description: "Initial column width in pixels or thousandths".into(),
            kind: Kind::Size,
            default: Value::Size(layout.width),
        },
        Field {
            name: "column_widths".into(),
            description: "Ordered width presets in thousandths".into(),
            kind: Kind::Ratios,
            default: Value::Ratios(defaults.column_widths),
        },
    ]
}

/// The settings and actions that a configuration can use.
///
/// ```
/// use wadi::desktop::{scrolling_definition, Command};
/// use wadi_engine::descriptor::*;
/// let scrolling = scrolling_definition()?;
/// let schema = lookup(&[scrolling.schema()], "scrolling")?;
/// assert_eq!(schema.version(), 1);
/// assert_eq!(schema.validate(&[])?.len(), 5);
/// let action = scrolling.resolve("stack_left", Source::Explicit)?;
/// assert_eq!(action, Some(Binding::Command(Command::Stack)));
/// # Ok::<(), String>(())
/// ```
pub fn scrolling_definition() -> Result<Definition<Command>, String> {
    let mut commands = Vec::new();
    let mut add = |name: &str, action| commands.push((name.to_owned(), action));
    for (suffix, direction) in [("left", Left), ("right", Right), ("up", Up), ("down", Down)] {
        add(&format!("move_{suffix}"), Command::Shift(direction));
        for (prefix, action) in [
            ("focus_output", Focus),
            ("move_to_output", MoveWindow),
            ("move_workspace_to_output", MoveWorkspace),
        ] {
            add(
                &format!("{prefix}_{suffix}"),
                Command::DirectionalOutput(direction, action),
            );
        }
    }
    for (name, action) in [
        ("stack_left", Command::Stack),
        ("split_right", Command::Split),
        ("stack_or_split_left", Command::StackOrSplit(Left)),
        ("stack_or_split_right", Command::StackOrSplit(Right)),
        ("focus_next_output", Command::NextOutput(Focus)),
        ("move_to_next_output", Command::NextOutput(MoveWindow)),
        (
            "move_workspace_to_next_output",
            Command::NextOutput(MoveWorkspace),
        ),
        ("next_workspace", Command::CycleWorkspace { forward: true }),
        (
            "previous_workspace",
            Command::CycleWorkspace { forward: false },
        ),
        (
            "workspace_up",
            Command::StepWorkspace {
                step: WorkspaceStep::Up,
                carry: false,
            },
        ),
        (
            "workspace_down",
            Command::StepWorkspace {
                step: WorkspaceStep::Down,
                carry: false,
            },
        ),
        (
            "move_to_workspace_up",
            Command::StepWorkspace {
                step: WorkspaceStep::Up,
                carry: true,
            },
        ),
        (
            "move_to_workspace_down",
            Command::StepWorkspace {
                step: WorkspaceStep::Down,
                carry: true,
            },
        ),
        ("widen", Command::Resize(Axis::Horizontal, 64)),
        ("narrow", Command::Resize(Axis::Horizontal, -64)),
        ("next_column_width", Command::CycleWidth { forward: true }),
        (
            "previous_column_width",
            Command::CycleWidth { forward: false },
        ),
        ("grow", Command::Resize(Axis::Vertical, 64)),
        ("shrink", Command::Resize(Axis::Vertical, -64)),
        ("reset_size", Command::ResetSize),
        ("toggle_floating", Command::ToggleFloating),
        ("switch_layer", Command::SwitchLayer),
    ] {
        add(name, action);
    }
    let workspace = |carry| match carry {
        false => Make::Number(|number| Command::Workspace {
            number,
            carry: false,
        }),
        true => Make::Number(|number| Command::Workspace {
            number,
            carry: true,
        }),
    };
    let size = |axis| match axis {
        Axis::Horizontal => Make::Size(|size| Command::SetSize(Axis::Horizontal, size)),
        Axis::Vertical => Make::Size(|size| Command::SetSize(Axis::Vertical, size)),
    };
    Definition::new("scrolling", 1, fields(), commands)?
        .with_arguments([
            ("workspace", workspace(false)),
            ("move_to_workspace", workspace(true)),
            ("column_width", size(Axis::Horizontal)),
            ("window_height", size(Axis::Vertical)),
        ])?
        .with_repeating(&[
            "move_left",
            "move_right",
            "move_up",
            "move_down",
            "widen",
            "narrow",
            "grow",
            "shrink",
        ])
}

impl Settings {
    /// Apply a partial edit. The legacy Lua width aliases map to one size.
    pub fn edited(&self, input: &[(String, Value)]) -> Result<Self, String> {
        let mut result = self.clone();
        for (name, value) in scrolling_definition()?.schema().validate(input)? {
            if !input.iter().any(|(n, _)| *n == name) {
                continue;
            }
            match (name.as_str(), value) {
                ("gaps", Value::Integer(n)) => result.layout.gap = n as i32,
                ("margin", Value::Integer(n)) => result.layout.margin = n as i32,
                ("center_focused_column", Value::Boolean(b)) => result.layout.center = b,
                ("default_column_width", Value::Size(size)) => result.layout.width = size,
                ("column_widths", Value::Ratios(ratios)) => result.column_widths = ratios,
                _ => return Err(format!("scrolling.{name} unsupported field")),
            }
        }
        Ok(result)
    }
}
