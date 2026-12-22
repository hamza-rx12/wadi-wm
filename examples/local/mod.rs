//! Programmatic two-policy host for the local development build.
use crate::floating_rust::{self, Floating};
use std::collections::BTreeMap;
use wadi::{
    desktop::{self, Scrolling},
    wm::{
        Candidate, Engine, Error,
        descriptor::{Binding, Definition, Source, Value, lookup},
    },
};

type Keys<C> = BTreeMap<char, Binding<C>>;
type Request<'a> = (char, &'a str, Source);

pub enum Active {
    Scrolling(Engine<Scrolling>, Keys<desktop::Command>),
    Floating(Engine<Floating>, Keys<floating_rust::Command>),
}

pub enum Prepared {
    Scrolling(Candidate<Scrolling, Keys<desktop::Command>>),
    Floating(Candidate<Floating, Keys<floating_rust::Command>>),
}

fn bindings<C: Copy>(def: &Definition<C>, requests: &[Request<'_>]) -> Result<Keys<C>, String> {
    let mut keys = Keys::new();
    for &(key, name, source) in requests {
        if let Some(action) = def.resolve(name, source)?
            && keys.insert(key, action).is_some()
        {
            return Err(format!("{} duplicate key {key:?}", def.schema().id()));
        }
    }
    Ok(keys)
}

impl Prepared {
    /// Resolve the complete set of effective bindings before activation.
    pub fn new(
        id: &str,
        options: &[(String, Value)],
        keys: &[Request<'_>],
        border: i32,
    ) -> Result<Self, String> {
        let scroll = desktop::scrolling_definition()?;
        let float = floating_rust::definition()?;
        let selected = lookup(&[scroll.schema(), float.schema()], id)?;
        if !(0..=256).contains(&border) {
            return Err("invalid host border".into());
        }
        if selected.id() == scroll.schema().id() {
            let mut settings = desktop::Settings::default().edited(options)?;
            settings.layout.border = border;
            Ok(Self::Scrolling(Candidate::new(
                settings,
                bindings(&scroll, keys)?,
            )))
        } else {
            Ok(Self::Floating(Candidate::new(
                floating_rust::Settings::new(options, border)?,
                bindings(&float, keys)?,
            )))
        }
    }

    /// Commit immediately after finishing the old event batch.
    pub fn commit(self, active: &mut Active) -> Result<(), Error> {
        match (self, &mut *active) {
            (Self::Scrolling(plan), Active::Scrolling(engine, keys)) => {
                plan.apply(engine, keys)?;
            }
            (Self::Floating(plan), Active::Floating(engine, keys)) => {
                plan.apply(engine, keys)?;
            }
            (Self::Scrolling(plan), Active::Floating(old, _)) => {
                let (engine, keys) = plan.switch(old, Scrolling::default())?;
                *active = Active::Scrolling(engine, keys);
            }
            (Self::Floating(plan), Active::Scrolling(old, _)) => {
                let (engine, keys) = plan.switch(old, Floating::default())?;
                *active = Active::Floating(engine, keys);
            }
        }
        Ok(())
    }
}
