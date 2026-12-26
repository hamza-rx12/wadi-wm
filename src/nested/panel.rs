//! Shows a mistake in the configuration on the screen, with a program that runs
//! only while there is one. A click ends it until the next mistake.
use super::{Host, config::Fault};
use std::{
    fmt::Write as _,
    fs::File,
    io::{self, Write as _},
    os::fd::OwnedFd,
    process::{Child, Command, Stdio},
};

/// The exit status of a panel whose display went away.
const LOST: i32 = 3;

#[derive(Default)]
pub(super) struct Panel {
    running: Option<(Child, File)>,
    /// What it shows, or would show without a click.
    text: Option<String>,
    /// Its display went away.
    lost: bool,
    /// Told to end, but not collected yet.
    ending: Vec<Child>,
}

/// The lines that wadi-panel reads. The first letter is their kind.
fn describe(fault: &Fault, defaults: bool, home: Option<&str>) -> String {
    let short = |text: &str| Fault::short(text, home);
    let mut out = String::new();
    let mut line = |kind: char, text: &str| {
        // One line stays one line, and only the end has a zero byte.
        let text = text.replace(['\n', '\r', '\0'], " ");
        let _ = writeln!(out, "{kind}{text}");
    };
    match (&fault.file, fault.line) {
        (Some(file), Some(number)) => line('p', &format!("{}:{number}", short(file))),
        (Some(file), None) => line('p', &short(file)),
        _ => line('p', "Configuration"),
    }
    line('m', &short(&fault.message));
    if let Some(hint) = &fault.hint {
        let mut letters = hint.chars();
        let first = letters.next().map(|c| c.to_uppercase().to_string());
        let hint = first.unwrap_or_default() + letters.as_str();
        line('h', &short(&hint));
    }
    let width = fault.excerpt.last().map_or(0, |(n, _)| n.to_string().len());
    for (number, text) in &fault.excerpt {
        let kind = if Some(*number) == fault.line {
            'e'
        } else {
            'c'
        };
        line(kind, &format!("{number:>width$} | {text}"));
    }
    line(
        'n',
        if defaults {
            "Wadi runs with its defaults until this is fixed. Click to hide."
        } else {
            "Your last working configuration is still in use. Click to hide."
        },
    );
    out.push('\0');
    out
}

impl Panel {
    /// Never waits. A panel that does not read is not worth a slow frame.
    fn tell(&mut self, text: &str) -> io::Result<()> {
        let Some((_, input)) = &mut self.running else {
            return Ok(());
        };
        if input.write(text.as_bytes())? < text.len() {
            return Err(io::Error::other("wadi-panel does not read"));
        }
        Ok(())
    }

    fn start(&mut self, display: &std::path::Path) -> io::Result<()> {
        let program = std::env::current_exe()?.with_file_name("wadi-panel");
        close_fds::set_fds_cloexec_threadsafe(3, &[]);
        let mut child = Command::new(program)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .env("WAYLAND_DISPLAY", display)
            .env_remove("WAYLAND_SOCKET")
            .env_remove("DISPLAY")
            .spawn()?;
        if let Some(input) = child.stdin.take() {
            let input = OwnedFd::from(input);
            rustix::fs::fcntl_setfl(&input, rustix::fs::OFlags::NONBLOCK)?;
            self.running = Some((child, input.into()));
        }
        Ok(())
    }

    /// It ends at the end of its input.
    fn hide(&mut self) {
        self.ending
            .extend(self.running.take().map(|(child, _)| child));
    }

    pub fn reap(&mut self) {
        let done = |child: &mut Child| matches!(child.try_wait(), Ok(Some(_)) | Err(_));
        self.ending.retain_mut(|child| !done(child));
        if let Some((child, _)) = &mut self.running
            && let Ok(Some(status)) = child.try_wait()
        {
            self.running = None;
            self.lost = status.code() == Some(LOST);
        }
    }
}

impl Host {
    pub(super) fn show_fault(&mut self, fault: Option<&Fault>, defaults: bool) {
        let home = std::env::var("HOME").ok();
        self.panel.text = fault.map(|fault| describe(fault, defaults, home.as_deref()));
        self.panel.lost = false;
        self.show_panel();
    }

    /// For a failure that no load can explain. A better message stays.
    pub(super) fn show_failure(&mut self, reason: &str) {
        if self.panel.text.is_none() {
            self.show_fault(Some(&Fault::new(reason)), true);
        }
    }

    /// Show it on another display.
    pub(super) fn move_panel(&mut self) {
        if self.panel.lost && !self.outputs.heads.is_empty() {
            self.panel.lost = false;
            self.show_panel();
        }
    }

    fn show_panel(&mut self) {
        let Some(text) = self.panel.text.take() else {
            self.panel.hide();
            return;
        };
        let known = self.panel.running.is_some() && self.panel.tell(&text).is_ok();
        if !known {
            self.start_panel(&text);
        }
        self.panel.text = Some(text);
    }

    fn start_panel(&mut self, text: &str) {
        self.panel.hide();
        let shown = (self.panel.start(&self.display)).and_then(|()| self.panel.tell(text));
        if let Err(error) = shown {
            self.panel.hide();
            diagnostic!("wadi-nested: cannot show this on the screen: wadi-panel: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mistake_becomes_lines_with_their_kind() {
        let mut fault = Fault {
            file: Some("/home/me/a.lua".into()),
            line: Some(10),
            hint: Some("did you mean \"gaps\"?".into()),
            excerpt: Box::new([(9, "x = {".into()), (10, "\tgapz = 1".into())]),
            ..Fault::new("layout has no\noption \"gapz\"\0")
        };
        assert_eq!(
            describe(&fault, false, Some("/home/me")),
            "p~/a.lua:10\nmlayout has no option \"gapz\" \nhDid you mean \"gaps\"?\nc 9 | x = {\ne10 | \tgapz = 1\nnYour last working configuration is still in use. Click to hide.\n\0"
        );
        fault = Fault::new("no");
        let text = describe(&fault, true, None);
        assert!(text.starts_with("pConfiguration\nmno\nnWadi runs with its defaults"));
    }
}
