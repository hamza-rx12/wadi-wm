//! Which setup runs. The root file names one, and a shortcut can switch to
//! another until logout or until the root file names a different one.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "nested", derive(serde::Serialize, serde::Deserialize))]
pub struct Setup {
    /// The one in the root file.
    pub named: String,
    pub running: String,
}

/// What a load should run in place of the setup that the root file names.
#[derive(Clone, Debug)]
pub struct Choice {
    /// Only while the root file still names this one. None always applies.
    pub while_named: Option<String>,
    pub name: String,
}

impl Choice {
    /// A reload keeps a switched setup only while it exists. Otherwise renaming
    /// it would block every reload.
    pub fn pick(choice: Option<&Self>, named: String, exists: impl Fn(&str) -> bool) -> Setup {
        let running = choice
            .filter(|c| {
                c.while_named
                    .as_ref()
                    .is_none_or(|n| *n == named && exists(&c.name))
            })
            .map_or_else(|| named.clone(), |c| c.name.clone());
        Setup { named, running }
    }
}

impl From<&Setup> for Choice {
    fn from(setup: &Setup) -> Self {
        Self {
            while_named: Some(setup.named.clone()),
            name: setup.running.clone(),
        }
    }
}

/// A name is one folder below setups, never a path.
pub fn valid(name: &str) -> bool {
    name.len() <= 64
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}
