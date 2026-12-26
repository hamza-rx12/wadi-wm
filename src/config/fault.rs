//! What went wrong in a configuration, in a form that a terminal, a log and
//! a panel on the screen can all show.
use super::sources::Tried;
use mlua::Error;
use std::{fmt, path::PathBuf};

/// A failed load. The text for people comes from `Display`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "nested", derive(serde::Serialize, serde::Deserialize))]
pub struct Fault {
    /// For display only. A path that is not text is shown with replacements.
    pub file: Option<String>,
    pub line: Option<u32>,
    pub message: String,
    /// A way to fix it, only where one is certain.
    pub hint: Option<String>,
    /// Numbered lines of the file around `line`.
    pub excerpt: Box<[(u32, String)]>,
    /// Every file that the load tried, also the ones it never got to.
    #[cfg_attr(feature = "nested", serde(skip))]
    pub tried: Tried,
}

impl Fault {
    pub fn new(message: impl fmt::Display) -> Self {
        Self {
            message: message.to_string(),
            ..Self::default()
        }
    }

    /// With the home folder written as `~`.
    pub fn short(text: &str, home: Option<&str>) -> String {
        match home.filter(|h| h.len() > 1 && h.starts_with('/')) {
            Some(home) => tilde(text, home),
            None => text.to_owned(),
        }
    }

    /// The text for a terminal, with the home folder written as `~`.
    pub fn render(&self, home: Option<&str>) -> String {
        let short = |text: &str| Self::short(text, home);
        let mut out = String::new();
        match (&self.file, self.line) {
            (Some(file), Some(line)) => out += &format!("{}:{line}: ", short(file)),
            (Some(file), None) => out += &format!("{}: ", short(file)),
            _ => {}
        }
        out += &short(&self.message);
        if let Some(hint) = &self.hint {
            out += &format!(", {}", short(hint));
        }
        let width = self
            .excerpt
            .iter()
            .map(|(n, _)| n.to_string().len())
            .max()
            .unwrap_or(0);
        for (number, text) in &self.excerpt {
            let mark = if Some(*number) == self.line { '>' } else { ' ' };
            out += &format!("\n{mark} {number:>width$} | {text}");
        }
        out
    }
}

/// The home folder as `~`, where it is a whole path or the start of one.
fn tilde(text: &str, home: &str) -> String {
    let path = |c: char| c.is_alphanumeric() || "._-".contains(c);
    let mut out = String::new();
    let mut end = 0;
    for (at, _) in text.match_indices(home) {
        let before = text[..at].chars().next_back();
        let after = text[at + home.len()..].chars().next();
        if at >= end && !before.is_some_and(path) && !after.is_some_and(path) {
            out += &text[end..at];
            out.push('~');
            end = at + home.len();
        }
    }
    out + &text[end..]
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let home = std::env::var("HOME").ok();
        f.write_str(&self.render(home.as_deref()))
    }
}

impl std::error::Error for Fault {}

/// An error that knows more than its message. Rust code that Lua calls raises
/// it, and `diagnose` turns it into a `Fault` at the end of the load.
#[derive(Clone, Debug)]
pub(super) struct Problem {
    pub message: String,
    pub hint: Option<String>,
    /// The name of a setting in the table that the call received.
    pub option: Option<String>,
    /// Where it happened, if the code that raises it knows better than Lua.
    pub file: Option<PathBuf>,
    pub line: Option<u32>,
}

impl Problem {
    pub fn new(message: impl fmt::Display) -> Self {
        Self {
            message: message.to_string(),
            hint: None,
            option: None,
            file: None,
            line: None,
        }
    }

    pub fn hint(mut self, hint: Option<String>) -> Self {
        self.hint = hint.or(self.hint);
        self
    }

    pub fn option(mut self, name: &str) -> Self {
        self.option = Some(name.to_owned());
        self
    }

    pub fn in_file(mut self, file: impl Into<PathBuf>) -> Self {
        self.file = Some(file.into());
        self
    }
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Problem {}

impl From<Problem> for Error {
    fn from(problem: Problem) -> Self {
        Error::external(problem)
    }
}

/// The one wording for a setting that nothing knows.
pub(super) fn unknown_option(scope: &str, name: &str, known: &[&str]) -> Error {
    Problem::new(format!("{scope} has no option {name:?}"))
        .option(name)
        .hint(did_you_mean(name, known.iter().copied()))
        .into()
}

pub(super) fn check_option(scope: &str, name: &str, known: &[&str]) -> mlua::Result<()> {
    if known.contains(&name) {
        Ok(())
    } else {
        Err(unknown_option(scope, name, known))
    }
}

pub(super) fn did_you_mean<'a>(
    name: &str,
    known: impl IntoIterator<Item = &'a str>,
) -> Option<String> {
    closest(name, known).map(|best| format!("did you mean {best:?}?"))
}

/// The one known name that is clearly nearest, if there is one.
fn closest<'a>(name: &str, known: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    let typed: Vec<char> = name.to_lowercase().chars().collect();
    let limit = (typed.len().saturating_sub(1) / 2).min(2);
    let mut best: Option<(usize, &str)> = None;
    let mut tie = false;
    for candidate in known {
        let other: Vec<char> = candidate.to_lowercase().chars().collect();
        if other.len().abs_diff(typed.len()) > limit {
            continue;
        }
        let distance = distance(&typed, &other);
        if distance > limit {
            continue;
        }
        match best {
            Some((nearest, found)) if distance == nearest => tie |= found != candidate,
            Some((nearest, _)) if distance > nearest => {}
            _ => {
                best = Some((distance, candidate));
                tie = false;
            }
        }
    }
    best.filter(|_| !tie).map(|(_, name)| name)
}

/// Edits to turn one into the other. Swapping neighbours counts once.
fn distance(a: &[char], b: &[char]) -> usize {
    let mut rows = vec![vec![0; b.len() + 1]; a.len() + 1];
    rows[0] = (0..=b.len()).collect();
    for (i, row) in rows.iter_mut().enumerate() {
        row[0] = i;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let same = usize::from(a[i - 1] != b[j - 1]);
            let mut best = (rows[i - 1][j] + 1)
                .min(rows[i][j - 1] + 1)
                .min(rows[i - 1][j - 1] + same);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                best = best.min(rows[i - 2][j - 2] + 1);
            }
            rows[i][j] = best;
        }
    }
    rows[a.len()][b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(name: &str, known: &[&str]) -> Option<String> {
        did_you_mean(name, known.iter().copied())
    }

    #[test]
    fn a_hint_needs_one_clearly_nearest_name() {
        let known = ["corner_radius", "shadow_size", "blur_size"];
        assert_eq!(
            near("corner_radios", &known).as_deref(),
            Some("did you mean \"corner_radius\"?")
        );
        // A swap of two letters is one edit.
        assert!(near("shadow_szie", &known).is_some());
        assert_eq!(
            near("Blur_Size", &known).as_deref(),
            Some("did you mean \"blur_size\"?")
        );
        // Too far, too short for its mistakes, or a tie.
        assert_eq!(near("opacity", &known), None);
        assert_eq!(near("ab", &["abcd"]), None);
        assert_eq!(near("gab", &["gap", "gag"]), None);
        assert_eq!(
            near("gaps", &["gaps"]).as_deref(),
            Some("did you mean \"gaps\"?")
        );
        assert_eq!(near("x", &[]), None);
    }

    #[test]
    fn long_names_cost_nothing() {
        let long = "a".repeat(1 << 20);
        assert_eq!(near(&long, &["gaps", "margin"]), None);
    }

    #[test]
    fn display_is_one_line_and_an_excerpt() {
        let fault = Fault {
            file: Some("/home/me/.config/wadi/a.lua".into()),
            line: Some(9),
            message: "appearance has no option \"corner_radios\"".into(),
            hint: Some("did you mean \"corner_radius\"?".into()),
            excerpt: Box::new([
                (8, "    inactive_border = \"#404650\",".into()),
                (9, "    corner_radios = 12,".into()),
                (10, "    title_bars = false,".into()),
            ]),
            tried: Tried::default(),
        };
        assert_eq!(
            fault.render(Some("/home/me")),
            "~/.config/wadi/a.lua:9: appearance has no option \"corner_radios\", did you mean \"corner_radius\"?\n   8 |     inactive_border = \"#404650\",\n>  9 |     corner_radios = 12,\n  10 |     title_bars = false,"
        );
        assert_eq!(Fault::new("x").render(None), "x");
    }
}
