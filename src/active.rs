//! Single live engine. Only the selected variant receives semantic events.
#[cfg(test)]
#[path = "active/tests.rs"]
mod tests;
use crate::{config::Config, config::policy::LuaPolicy, floating_rust as float};
use wadi::{
    desktop::{Command, Placement, Scrolling},
    layout::WindowId,
    wm::{Abilities, Candidate, Decisions, Engine, Error, Event, Live, Past, Policy},
};

// There is only one, and it never moves on a busy path.
#[allow(clippy::large_enum_variant)]
pub enum Active {
    Native(Engine<Scrolling>),
    Lua(Engine<LuaPolicy>),
    Float(Engine<float::Floating>),
}

impl Default for Active {
    fn default() -> Self {
        Self::Native(Engine::default())
    }
}

macro_rules! delegate {
    ($self:expr, $wm:ident => $body:expr) => {
        match $self {
            Self::Native($wm) => $body,
            Self::Lua($wm) => $body,
            Self::Float($wm) => $body,
        }
    };
}

#[derive(Clone, Copy)]
pub enum Action {
    Scroll(Command),
    Lua(usize),
    Float(float::Command),
}

fn translate<C, P>(
    event: Event<Action, Placement>,
    placement: impl FnOnce(Placement) -> P,
    command: impl FnOnce(Action) -> Option<C>,
) -> Option<Event<C, P>> {
    Some(match event {
        Event::OpenWith(w, p) => Event::OpenWith(w, placement(p)),
        Event::Command(c) => Event::Command(command(c)?),
        Event::Focus(id) => Event::Focus(id),
        Event::Reveal(id) => Event::Reveal(id),
        Event::Maximize(id, on) => Event::Maximize(id, on),
        Event::Minimize(id) => Event::Minimize(id),
        Event::Workspace(output, number) => Event::Workspace(output, number),
        Event::Navigate(dir) => Event::Navigate(dir),
        Event::Change(c) => Event::Change(c),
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
    })
}

impl Active {
    pub fn new(config: &mut Config) -> Self {
        if let Some(lua) = config.lua.take() {
            let (policy, settings) = *lua;
            Self::Lua(Engine::new(policy, settings))
        } else if let Some(settings) = &config.floating {
            Self::Float(Engine::new(float::Floating::default(), settings.clone()))
        } else {
            Self::Native(Engine::new(Scrolling::default(), config.scrolling()))
        }
    }
    pub fn live(&self) -> &Live {
        delegate!(self,w=>w.live())
    }
    pub fn decisions(&self) -> &Decisions {
        delegate!(self,w=>w.decisions())
    }
    /// River does not ask a client for these.
    #[allow(dead_code)]
    pub fn abilities(&self) -> Abilities {
        delegate!(self,w=>w.policy().abilities())
    }
    pub fn dirty(&self) -> bool {
        delegate!(self,w=>w.dirty())
    }
    pub fn failed(&self) -> bool {
        delegate!(self,w=>w.failed())
    }
    pub fn finish(&mut self) -> Result<&Decisions, Error> {
        delegate!(self,w=>w.finish())
    }
    // A lifecycle update may already have moved selection. A Lua update
    // can defer that choice until propose, so compare against accepted
    // focus in that case. Close requests still require a confirmed ID.
    pub fn focus_before_actions(&self) -> Option<WindowId> {
        if self.failed() || !self.dirty() {
            return self.decisions().focus();
        }
        match self {
            Self::Lua(w) if w.policy().undecided => self.decisions().focus(),
            _ => self.selected(),
        }
    }

    pub fn selected(&self) -> Option<WindowId> {
        match self {
            Self::Native(w) => w.policy().selected(),
            Self::Lua(w) => w
                .policy()
                .selected
                .filter(|id| w.live().window(*id).is_some()),
            Self::Float(w) => w.policy().focus(w.live()),
        }
    }
    pub fn dragging(&self, id: WindowId) -> bool {
        delegate!(self,w=>w.policy().dragging(id))
    }
    pub fn workspace(&self) -> u32 {
        match self {
            Self::Native(w) => w.policy().workspace(),
            _ => 0,
        }
    }
    pub fn recover(self, config: &Config) -> Self {
        Self::Native(delegate!(self,w=>Scrolling::recover(w, config.scrolling())))
    }
    pub fn push(&mut self, event: Event<Action, Placement>) -> Result<bool, Error> {
        match self {
            Self::Native(w) => translate(
                event,
                |p| p,
                |a| {
                    if let Action::Scroll(c) = a {
                        Some(c)
                    } else {
                        None
                    }
                },
            )
            .map_or(Ok(false), |e| w.push(e)),
            Self::Lua(w) => translate(
                event,
                |_| (),
                |a| {
                    if let Action::Lua(c) = a {
                        Some(c)
                    } else {
                        None
                    }
                },
            )
            .map_or(Ok(false), |e| w.push(e)),
            Self::Float(w) => translate(
                event,
                |_| (),
                |a| {
                    if let Action::Float(c) = a {
                        Some(c)
                    } else {
                        None
                    }
                },
            )
            .map_or(Ok(false), |e| w.push(e)),
        }
    }
    fn switch<P: Policy>(
        &self,
        plan: Candidate<P, Config>,
        policy: P,
    ) -> Result<(Engine<P>, Config), Error> {
        delegate!(self,w=>plan.switch(w,policy))
    }
    pub fn reload(
        &mut self,
        current: &mut Config,
        mut next: Config,
    ) -> Result<(bool, Config), Error> {
        let (engine, config) = if let Some(lua) = next.lua.take() {
            let (mut policy, settings) = *lua;
            if let Self::Lua(w) = self
                && policy.same_code(w.policy())
                && (w.settings() == &settings || policy.retains_state())
            {
                return Candidate::new(settings, next).apply_with(
                    w,
                    current,
                    |old, live, settings| {
                        policy.adopt(old).map_err(Error::Policy)?;
                        let past = Past::default(); // Its own state knows more.
                        policy
                            .initialize(live, &past, settings)
                            .map_err(Error::Policy)?;
                        Ok(policy)
                    },
                );
            }
            let (w, c) = self.switch(Candidate::new(settings, next), policy)?;
            (Self::Lua(w), c)
        } else if let Some(settings) = next.floating.clone() {
            let plan = Candidate::new(settings, next);
            if let Self::Float(w) = self {
                return plan.apply(w, current);
            }
            let (w, c) = self.switch(plan, float::Floating::default())?;
            (Self::Float(w), c)
        } else {
            let plan = Candidate::new(next.scrolling(), next);
            if let Self::Native(w) = self {
                return plan.apply(w, current);
            }
            let (w, c) = self.switch(plan, Scrolling::default())?;
            (Self::Native(w), c)
        };
        *self = engine;
        Ok((true, std::mem::replace(current, config)))
    }
}
