use super::{Native, Plugin};
use crate::desktop::{Command, Scrolling, Settings, scrolling_definition};
use wadi_engine::{
    Live,
    descriptor::{Definition, Value},
};

impl Native for Scrolling {
    const ID: &'static str = "scrolling";
    fn definition() -> Result<Definition<Command>, String> {
        scrolling_definition()
    }
}

impl Plugin for Scrolling {
    fn settings(&self, options: &[(String, Value)], border: i32) -> Result<Settings, String> {
        let mut settings = Settings::default().edited(options)?;
        settings.layout.border = border;
        Ok(settings)
    }
    fn renew(self, old: &Self, _: &Live, _: &Settings) -> Result<Self, &'static str> {
        Ok(old.clone())
    }
}
