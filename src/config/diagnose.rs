//! Turn what Lua and mlua report into a `Fault`: the message without a stack
//! traceback, and the place in the user's own file where it went wrong.
use super::{
    fault::{Fault, Problem},
    sources::{Chunk, Sources, Tried},
};
use mlua::Error;
use std::path::Path;

const MAX_MESSAGE: usize = 1024;
/// How far below a call to look for the setting that is wrong.
const MAX_SCAN: usize = 400;

/// Where and what, found in the error and its layers of Rust callbacks.
/// `fallback` is the file to name when nothing else is known.
pub(super) fn locate(
    error: &Error,
    chunk: &dyn Fn(&str) -> Chunk,
    fallback: Option<&Path>,
) -> Problem {
    // Each Rust callback adds a layer, and the innermost one has the whole stack.
    let mut stacks = Vec::new();
    let mut root = error;
    loop {
        match root {
            Error::CallbackError { traceback, cause } => {
                stacks.push(traceback.clone());
                root = cause;
            }
            Error::WithContext { cause, .. } => root = cause,
            _ => break,
        }
    }
    stacks.reverse();
    let mut ambiguous = false;
    let mut problem = match error.downcast_ref::<Problem>() {
        Some(problem) => problem.clone(),
        None => {
            let text = match root {
                Error::RuntimeError(text) | Error::SyntaxError { message: text, .. } => {
                    text.clone()
                }
                other => argument_trouble(other).unwrap_or_else(|| other.to_string()),
            };
            let (message, stack) = text.split_once("\nstack traceback:").unwrap_or((&text, ""));
            stacks.push(stack.to_owned());
            let mut problem = Problem::new(message.trim_end());
            if let Some((name, line, rest)) = split_place(message) {
                match chunk(name) {
                    Chunk::File(file) => {
                        problem = Problem::new(rest).in_file(file);
                        problem.line = Some(line);
                    }
                    Chunk::Ambiguous => {
                        problem = Problem::new(rest);
                        ambiguous = true;
                    }
                    Chunk::Foreign if name.starts_with("wadi ") => problem.message = rest.into(),
                    Chunk::Foreign => {}
                }
            }
            problem
        }
    };
    if problem.file.is_none() && !ambiguous {
        match frame(&stacks, chunk) {
            Frame::Found(file, line) => {
                problem.file = Some(file);
                problem.line = Some(line);
            }
            Frame::Ambiguous => {}
            Frame::None => problem.file = fallback.map(Path::to_owned),
        }
    }
    if let Some((message, hint)) = module_trouble(&problem.message) {
        problem.message = message;
        problem.hint = hint;
    }
    problem
}

/// `name:12: text` as Lua writes the place of an error.
fn split_place(message: &str) -> Option<(&str, u32, &str)> {
    let mut from = 0;
    while let Some(colon) = message[from..].find(':').map(|i| i + from) {
        let digits = message[colon + 1..]
            .bytes()
            .take_while(u8::is_ascii_digit)
            .count();
        if digits > 0
            && let Some(rest) = message[colon + 1 + digits..].strip_prefix(": ")
            && let Ok(line) = message[colon + 1..colon + 1 + digits].parse()
            && !message[..colon].contains('\n')
        {
            return Some((&message[..colon], line, rest));
        }
        from = colon + 1;
    }
    None
}

enum Frame {
    Found(std::path::PathBuf, u32),
    Ambiguous,
    None,
}

/// The innermost frame that is in a file of the user.
fn frame(stacks: &[String], chunk: &dyn Fn(&str) -> Chunk) -> Frame {
    for stack in stacks {
        for line in stack.lines() {
            let Some((place, _)) = line.trim().split_once(": in ") else {
                continue;
            };
            let Some((name, number)) = place.rsplit_once(':') else {
                continue;
            };
            let Ok(number) = number.parse() else { continue };
            match chunk(name) {
                Chunk::File(file) => return Frame::Found(file, number),
                Chunk::Ambiguous => return Frame::Ambiguous,
                Chunk::Foreign => {}
            }
        }
    }
    Frame::None
}

/// A call that got the wrong kind of value, in words.
fn argument_trouble(error: &Error) -> Option<String> {
    let Error::BadArgument { pos, cause, .. } = error else {
        return None;
    };
    let Error::FromLuaConversionError { from, to, .. } = &**cause else {
        return None;
    };
    let wanted = match to.as_str() {
        "f32" | "f64" => "a number".to_owned(),
        n if n.starts_with(['i', 'u']) && n[1..].bytes().all(|b| b.is_ascii_digit()) => {
            "a whole number".to_owned()
        }
        other => format!("a {}", other.to_lowercase()),
    };
    Some(format!("argument {pos} must be {wanted}, not a {from}"))
}

/// What Lua says when `require` finds no module: a line for each place it
/// looked. A line that is something else says why a file could not be used.
fn module_trouble(message: &str) -> Option<(String, Option<String>)> {
    let (name, rest) = message
        .strip_prefix("module '")?
        .split_once("' not found:")?;
    let path = name.replace('.', "/");
    let mut folders: Vec<String> = Vec::new();
    let mut reasons: Vec<&str> = Vec::new();
    for line in rest.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let Some(file) = line
            .strip_prefix("no file '")
            .and_then(|f| f.strip_suffix('\''))
        else {
            if !line.starts_with("no field ") && !line.starts_with("can't load C modules") {
                reasons.push(line);
            }
            continue;
        };
        let folder = [format!("/{path}.lua"), format!("/{path}/init.lua")]
            .iter()
            .find_map(|end| file.strip_suffix(end.as_str()));
        if let Some(folder) = folder
            && !folders.iter().any(|f| f == folder)
        {
            folders.push(folder.to_owned());
        }
    }
    if !reasons.is_empty() {
        return Some((format!("module {name:?}: {}", reasons.join(", ")), None));
    }
    let hint = (!folders.is_empty()).then(|| format!("looked in {}", folders.join(", ")));
    Some((format!("module {name:?} not found"), hint))
}

/// The setting that a message such as `layout.gaps expected an integer` is about.
fn named_setting(message: &str) -> Option<String> {
    let word = message.split_whitespace().next()?;
    let (_, name) = word.rsplit_once('.')?;
    let name = name.split('[').next()?;
    let plain = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_';
    (!name.is_empty() && word.chars().all(|c| plain(c) || ".[]".contains(c)))
        .then(|| name.to_owned())
}

/// The line, from `from` on, that gives this setting a value. With `dotted`
/// only `x.name = ...` counts, for a setting that is assigned one at a time.
fn setting_line(text: &str, name: &str, from: u32, dotted: bool) -> Option<u32> {
    let skip = from.saturating_sub(1) as usize;
    text.lines()
        .enumerate()
        .skip(skip)
        .take(MAX_SCAN)
        .find(|(_, line)| assigns(line, name, dotted))
        .map(|(i, _)| i as u32 + 1)
}

fn assigns(line: &str, name: &str, dotted: bool) -> bool {
    let code = line.split("--").next().unwrap_or(line);
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let spellings = [
        name.to_owned(),
        format!("[\"{name}\"]"),
        format!("['{name}']"),
    ];
    spellings.iter().enumerate().any(|(kind, spelling)| {
        code.match_indices(spelling.as_str()).any(|(at, _)| {
            let before = code[..at].chars().next_back();
            let placed = match (kind, dotted) {
                (_, true) => before == Some('.'),
                (0, false) => !before.is_some_and(word),
                _ => true,
            };
            let rest = code[at + spelling.len()..].trim_start();
            placed && rest.starts_with('=') && !rest.starts_with("==")
        })
    })
}

fn excerpt(text: &str, line: u32) -> Box<[(u32, String)]> {
    let first = line.saturating_sub(1).max(1);
    text.lines()
        .enumerate()
        .skip(first as usize - 1)
        .take(line.saturating_sub(first) as usize + 2)
        .map(|(i, text)| {
            let text = text.trim_end().replace('\t', "    ");
            let end = text.floor_char_boundary(160);
            (i as u32 + 1, text[..end].to_owned())
        })
        .collect()
}

/// A failed load, with the lines around the place.
pub(super) fn fault(error: &Error, sources: &Sources, main: &Path) -> Fault {
    let problem = locate(error, &|name| sources.chunk(name), Some(main));
    let text = problem.file.as_deref().and_then(|file| sources.text(file));
    let mut line = problem.line;
    let option = problem
        .option
        .clone()
        .or_else(|| named_setting(&problem.message));
    if let (Some(text), Some(option)) = (&text, &option) {
        line = match line {
            Some(call) => setting_line(text, option, call, false).or(line),
            None => setting_line(text, option, 1, true),
        };
    }
    let mut fault = finished(problem, line);
    if let (Some(text), Some(line)) = (&text, line) {
        let mut lines = excerpt(text, line).into_vec();
        // A mistake at the end of the file is on a line that is empty.
        if lines.last().is_some_and(|(n, _)| *n + 1 == line) {
            lines.push((line, String::new()));
        }
        fault.excerpt = lines.into();
    }
    fault
}

/// An error in a key callback. The texts are gone, so there is no excerpt.
pub(super) fn run_time(error: &Error, tried: &Tried) -> Fault {
    let problem = locate(error, &|name| tried.chunk(name), None);
    let line = problem.line;
    finished(problem, line)
}

fn finished(problem: Problem, line: Option<u32>) -> Fault {
    let mut message = problem.message;
    message.truncate(message.floor_char_boundary(MAX_MESSAGE));
    Fault {
        file: problem.file.map(|f| f.to_string_lossy().into_owned()),
        line,
        message,
        hint: problem.hint,
        ..Fault::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_and_settings_are_found_in_text() {
        assert_eq!(
            split_place("a/b.lua:12: boom"),
            Some(("a/b.lua", 12, "boom"))
        );
        assert_eq!(split_place("no place here"), None);
        assert_eq!(split_place("at 10:30 it broke: x"), None);
        let text =
            "w.appearance {\n  -- corner_radios = 1\n  a = 1,\n  [\"corner_radios\"] = 2,\n}";
        assert_eq!(setting_line(text, "corner_radios", 1, false), Some(4));
        assert_eq!(setting_line(text, "corner_radios", 5, false), None);
        assert_eq!(
            setting_line("xcorner = 1\ncorner == 2\ncorner = 3", "corner", 1, false),
            Some(3)
        );
        assert_eq!(
            setting_line("a = 1\nwm.gaps = 2\ngaps = 3", "gaps", 1, true),
            Some(2)
        );
    }

    #[test]
    fn a_missing_module_lists_the_folders() {
        let text = "module 'a.b' not found:\n\tno field package.preload['a.b']\n\tno file '/x/a/b.lua'\n\tno file '/x/a/b/init.lua'\n\tno file '/y/a/b.lua'\n\t\n\tcan't load C modules";
        assert_eq!(
            module_trouble(text),
            Some((
                "module \"a.b\" not found".into(),
                Some("looked in /x, /y".into())
            ))
        );
        let broken = "module 'p' not found:\n\tno field package.preload['p']\n\t/x/p.lua: expected a regular file";
        assert_eq!(
            module_trouble(broken),
            Some((
                "module \"p\": /x/p.lua: expected a regular file".into(),
                None
            ))
        );
    }
}
