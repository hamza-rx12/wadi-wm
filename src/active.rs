//! Single live engine. Only the selected variant receives semantic events.
use crate::{config::Config, floating_rust as float};
use wadi::{
    desktop::{Command, Placement, Scrolling},
    layout::WindowId,
    wm::{Candidate, Decisions, Engine, Error, Event, Live, Policy},
};

pub enum Active {
    Native(Engine<Scrolling>),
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
            Self::Float($wm) => $body,
        }
    };
}

pub enum Action {
    Scroll(Command),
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
        Event::Navigate(dir) => Event::Navigate(dir),
        Event::Change(c) => Event::Change(c),
        Event::BeginDrag {
            sample,
            moving,
            kind,
        } => Event::BeginDrag {
            sample,
            moving,
            kind,
        },
        Event::Drag { id, delta } => Event::Drag { id, delta },
        Event::EndDrag(id) => Event::EndDrag(id),
    })
}

impl Active {
    pub fn new(config: &Config) -> Self {
        if let Some(settings) = &config.floating {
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
    pub fn dirty(&self) -> bool {
        delegate!(self,w=>w.dirty())
    }
    pub fn failed(&self) -> bool {
        delegate!(self,w=>w.failed())
    }
    pub fn finish(&mut self) -> Result<&Decisions, Error> {
        delegate!(self,w=>w.finish())
    }
    pub fn selected(&self) -> Option<WindowId> {
        match self {
            Self::Native(w) => w.policy().selected(),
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
        Self::Native(delegate!(self,w=>w.into_recovery(config.scrolling())))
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
    pub fn reload(&mut self, current: &mut Config, next: Config) -> Result<(bool, Config), Error> {
        let (engine, config) = if let Some(settings) = next.floating.clone() {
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
