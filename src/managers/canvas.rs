//! A window manager for tests that uses nothing but the engine.
#[allow(dead_code)]
#[path = "../../crates/engine/tests/canvas/mod.rs"]
mod source;

use super::{Native, Plugin};
pub use source::Canvas;
use source::Settings;
use wadi_engine::{
    Live,
    descriptor::{Definition, Field, Kind, Value},
};

impl Native for Canvas {
    const ID: &'static str = "canvas";
    fn definition() -> Result<Definition<()>, String> {
        let trap = Field {
            name: "trap".into(),
            description: "Fail when the view should move up.".into(),
            kind: Kind::Boolean,
            default: Value::Boolean(false),
        };
        Definition::new(Self::ID, 1, vec![trap], Vec::new())
    }
}

impl Plugin for Canvas {
    fn settings(&self, options: &[(String, Value)], border: i32) -> Result<Settings, String> {
        let trap = options.contains(&("trap".into(), Value::Boolean(true)));
        Ok(Settings { border, trap })
    }
    fn renew(self, old: &Self, _: &Live, _: &Settings) -> Result<Self, &'static str> {
        Ok(old.clone())
    }
}
