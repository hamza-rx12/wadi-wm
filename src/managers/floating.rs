use super::{Native, Plugin};
use crate::floating_rust::{Command, Floating, Settings, definition};
use wadi_engine::{
    Live,
    descriptor::{Definition, Value},
};

impl Native for Floating {
    const ID: &'static str = "floating_rust";
    fn definition() -> Result<Definition<Command>, String> {
        definition()
    }
}

impl Plugin for Floating {
    fn settings(&self, options: &[(String, Value)], border: i32) -> Result<Settings, String> {
        Settings::new(options, border)
    }
    fn renew(self, old: &Self, _: &Live, _: &Settings) -> Result<Self, &'static str> {
        Ok(old.clone())
    }
}
