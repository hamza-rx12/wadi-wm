//! Every window manager of this program, and the one interface through which
//! the rest of it uses them. Nothing else asks which one is running.
#[cfg(feature = "nested-fixture")]
mod canvas;
mod floating;
mod scrolling;
#[cfg(test)]
pub(crate) mod tests;

use crate::{
    config::policy::Trouble,
    desktop::{Placement, Scrolling},
    floating_rust::Floating,
    input::WmAction,
};
use std::{any::Any, rc::Rc};
use wadi_engine::{
    Accepted, Candidate, Engine, Error, Event, Handover, Inventory, Live, Wm,
    descriptor::{Action, Definition, Descriptor, Value},
    state::{Reader, put, put_bytes},
};

/// One line for each. The first is the standard one: it runs without a
/// configuration, and `wadi.layout` and the functions of `wadi` belong to it.
const LIST: &[Listed] = &[
    listed::<Scrolling>(),
    listed::<Floating>(),
    // Only for tests.
    #[cfg(feature = "nested-fixture")]
    listed::<canvas::Canvas>(),
];

struct Listed {
    id: &'static str,
    load: fn() -> Box<dyn Available>,
}

const fn listed<W: Native>() -> Listed {
    Listed {
        id: W::ID,
        load: || {
            // It is made of constants, and a test loads every one.
            let definition = W::definition().expect("invalid definition");
            prepare(W::default(), Rc::new(definition))
        },
    }
}

pub fn names() -> impl Iterator<Item = &'static str> {
    LIST.iter().map(|wm| wm.id)
}

/// Whether it is part of the program. Every other one is a file.
pub fn built_in(id: &str) -> bool {
    names().any(|name| name == id)
}

pub fn load(id: &str) -> Option<Box<dyn Available>> {
    let wm = LIST.iter().find(|wm| wm.id == id)?;
    Some((wm.load)())
}

pub fn standard() -> Box<dyn Available> {
    (LIST[0].load)()
}

/// What this program needs from a [Wm] beside its decisions.
pub trait Plugin: Wm<Placement: Rule, Command: Copy> + 'static {
    /// From checked options, which are complete.
    fn settings(&self, options: &[(String, Value)], border: i32) -> Result<Self::Settings, String>;
    /// Whether this one can go on where `old` is. Otherwise it starts over from
    /// the live windows.
    fn follows(&self, _old: &Self, _changed: bool) -> bool {
        true
    }
    /// Go on where `old` is, with other settings. `old` may stay in use, so
    /// share nothing with it.
    fn renew(
        self,
        old: &Self,
        live: &Live,
        settings: &Self::Settings,
    ) -> Result<Self, &'static str>
    where
        Self: Sized;
    /// More about its next failure than the error says.
    fn trouble(&self) -> Trouble {
        Trouble::default()
    }
}

/// One that is part of the program.
pub trait Native: Plugin + Default {
    const ID: &'static str;
    fn definition() -> Result<Definition<Self::Command>, String>;
}

/// How a placement rule of the configuration reaches a WM.
pub trait Rule {
    const USED: bool;
    fn new(placement: Placement) -> Self;
}

impl Rule for () {
    const USED: bool = false;
    fn new(_: Placement) {}
}

impl Rule for Placement {
    const USED: bool = true;
    fn new(placement: Placement) -> Self {
        placement
    }
}

/// One that a configuration can choose.
pub trait Available {
    fn schema(&self) -> &Descriptor;
    fn uses_rules(&self) -> bool;
    fn choose(
        self: Box<Self>,
        options: &[(String, Value)],
        border: i32,
    ) -> Result<Box<dyn Chosen>, String>;
}

/// One with its settings, ready to start.
pub trait Chosen: Any {
    fn trouble(&self) -> Trouble;
    fn start(self: Box<Self>) -> Box<dyn Running>;
    /// Take over from a running one, and say whether anything changed. The same
    /// WM keeps its arrangement. After an error the old one goes on.
    fn replace(self: Box<Self>, running: &mut Box<dyn Running>) -> Result<bool, Error>;
}

/// The one in use. Every event costs one indirect call.
pub trait Running: Any {
    fn schema(&self) -> &Descriptor;
    /// An action of another WM does nothing.
    fn push(&mut self, event: Event<WmAction, Placement>) -> Result<bool, Error>;
    fn finish(&mut self) -> Result<&Accepted, Error>;
    fn accepted(&self) -> &Accepted;
    fn live(&self) -> &Live;
    /// See [Plugin::trouble].
    fn trouble(&self) -> Trouble;
    #[cfg(test)]
    fn dirty(&self) -> bool;
    #[cfg(test)]
    fn failed(&self) -> bool;
    fn handover(&self) -> Result<Handover, Error>;
    /// See [Engine::save]. The bytes also say which WM they belong to.
    fn save(&self, out: &mut Vec<u8>) -> bool;
    fn restore(&mut self, inventory: Inventory, state: &[u8]) -> Result<(), String>;
}

/// The actions of a WM for shortcuts, without the argument that some need.
pub fn actions(schema: &Descriptor) -> impl Iterator<Item = (&Action, WmAction)> {
    let wm: Rc<str> = schema.id().into();
    let actions = schema.actions().iter().enumerate();
    actions.map(move |(place, action)| {
        let command = WmAction {
            wm: wm.clone(),
            place,
            argument: None,
            repeats: action.repeats,
        };
        (action, command)
    })
}

struct Prepared<W: Wm> {
    wm: W,
    definition: Rc<Definition<W::Command>>,
}

pub(crate) fn prepare<W: Plugin>(
    wm: W,
    definition: Rc<Definition<W::Command>>,
) -> Box<dyn Available> {
    Box::new(Prepared { wm, definition })
}

impl<W: Plugin> Available for Prepared<W> {
    fn schema(&self) -> &Descriptor {
        self.definition.schema()
    }
    fn uses_rules(&self) -> bool {
        W::Placement::USED
    }
    fn choose(
        self: Box<Self>,
        options: &[(String, Value)],
        border: i32,
    ) -> Result<Box<dyn Chosen>, String> {
        let options = self.schema().validate(options)?;
        let settings = self.wm.settings(&options, border)?;
        Ok(Box::new(Ready {
            prepared: *self,
            settings,
        }))
    }
}

struct Ready<W: Wm> {
    prepared: Prepared<W>,
    settings: W::Settings,
}

impl<W: Plugin> Chosen for Ready<W> {
    fn trouble(&self) -> Trouble {
        self.prepared.wm.trouble()
    }

    fn start(self: Box<Self>) -> Box<dyn Running> {
        let Prepared { wm, definition } = self.prepared;
        Started::boxed(Engine::new(wm, self.settings), definition)
    }

    fn replace(self: Box<Self>, running: &mut Box<dyn Running>) -> Result<bool, Error> {
        let Self { prepared, settings } = *self;
        let Prepared { wm, definition } = prepared;
        let same: &mut dyn Any = &mut **running;
        if let Some(Started { engine, .. }) = same.downcast_mut::<Started<W>>()
            && wm.follows(engine.wm(), *engine.settings() != settings)
        {
            let renew = |old: &W, live: &Live, settings: &W::Settings| {
                wm.renew(old, live, settings).map_err(Error::Policy)
            };
            let plan = Candidate::new(settings, ());
            let (changed, ()) = plan.apply_with(engine, &mut (), renew)?;
            return Ok(changed);
        }
        let engine = running.handover()?.start(wm, settings)?;
        *running = Started::boxed(engine, definition);
        Ok(true)
    }
}

struct Started<W: Wm> {
    engine: Engine<W>,
    definition: Rc<Definition<W::Command>>,
}

impl<W: Plugin> Started<W> {
    fn boxed(engine: Engine<W>, definition: Rc<Definition<W::Command>>) -> Box<dyn Running> {
        let engine = engine.with_abilities(definition.schema().abilities());
        Box::new(Self { engine, definition })
    }

    fn command(&self, action: &WmAction) -> Option<W::Command> {
        if *action.wm != *self.definition.schema().id() {
            return None;
        }
        self.definition.command(action.place, action.argument)
    }
}

impl<W: Plugin> Running for Started<W> {
    fn schema(&self) -> &Descriptor {
        self.definition.schema()
    }

    fn push(&mut self, event: Event<WmAction, Placement>) -> Result<bool, Error> {
        let event = match event {
            Event::OpenWith(w, p) => Event::OpenWith(w, W::Placement::new(p)),
            Event::Command(action) => match self.command(&action) {
                Some(command) => Event::Command(command),
                None => return Ok(false),
            },
            Event::Focus(id) => Event::Focus(id),
            Event::Reveal(id) => Event::Reveal(id),
            Event::Maximize(id, on) => Event::Maximize(id, on),
            Event::Minimize(id) => Event::Minimize(id),
            Event::Workspace(output, number) => Event::Workspace(output, number),
            Event::Navigate(direction) => Event::Navigate(direction),
            Event::Change(change) => Event::Change(change),
            Event::BeginDrag {
                sample,
                moving,
                kind,
                grip,
            } => Event::BeginDrag {
                sample,
                moving,
                kind,
                grip,
            },
            Event::Drag { id, delta } => Event::Drag { id, delta },
            Event::EndDrag(id) => Event::EndDrag(id),
        };
        self.engine.push(event)
    }

    fn finish(&mut self) -> Result<&Accepted, Error> {
        self.engine.finish()
    }
    fn accepted(&self) -> &Accepted {
        self.engine.accepted()
    }
    fn live(&self) -> &Live {
        self.engine.live()
    }
    fn trouble(&self) -> Trouble {
        self.engine.wm().trouble()
    }
    #[cfg(test)]
    fn dirty(&self) -> bool {
        self.engine.dirty()
    }
    #[cfg(test)]
    fn failed(&self) -> bool {
        self.engine.failed()
    }
    fn handover(&self) -> Result<Handover, Error> {
        self.engine.handover()
    }

    fn save(&self, out: &mut Vec<u8>) -> bool {
        put_bytes(out, self.schema().id().as_bytes());
        put(out, self.schema().version().into());
        self.engine.save(out)
    }

    fn restore(&mut self, inventory: Inventory, state: &[u8]) -> Result<(), String> {
        let mut state = Reader::new(state);
        let schema = self.definition.schema();
        if state.bytes() != Some(schema.id().as_bytes())
            || state.number() != Some(schema.version().into())
        {
            return Err("it belongs to another window manager".into());
        }
        let result = self.engine.restore(inventory, state.rest());
        result.map(|_| ()).map_err(|e| format!("{e:?}"))
    }
}
