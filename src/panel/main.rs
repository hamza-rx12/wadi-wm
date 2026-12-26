//! Shows what is wrong with the configuration. Wadi's own compositor starts this
//! program for an error and writes it to standard input. The end of the input ends
//! the program, and so does a click. It never takes the keyboard.
//!
//! One message is lines with a letter for their kind, and ends with a zero byte.
#![forbid(unsafe_code)]

mod canvas;
mod text;
mod window;

use canvas::{Canvas, Color, Rect};
use text::{Cell, Face, Fonts};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Place,
    Message,
    Hint,
    Code,
    /// The line with the mistake.
    Wrong,
    Note,
}

#[derive(Default, PartialEq, Eq, Debug)]
struct Message(Vec<(Kind, String)>);

impl Message {
    fn parse(text: &str) -> Self {
        let lines = text.lines().filter_map(|line| {
            let mut chars = line.chars();
            let kind = match chars.next()? {
                'p' => Kind::Place,
                'm' => Kind::Message,
                'h' => Kind::Hint,
                'c' => Kind::Code,
                'e' => Kind::Wrong,
                'n' => Kind::Note,
                _ => return None,
            };
            // Tabs and other control characters have no letter.
            let text = chars.as_str().replace('\t', "    ");
            Some((kind, text.replace(char::is_control, "")))
        });
        Self(lines.collect())
    }
}

/// Tells Wadi that the screen went away, and to start this again.
const LOST: i32 = 3;

/// Logical pixels.
const SIZE: f32 = 14.;
const PADDING: f32 = 16.;
const GAP: f32 = 8.;
const ACCENT: f32 = 4.;
const COLUMNS: std::ops::RangeInclusive<usize> = 48..=100;

const BACKGROUND: Color = [0x1c, 0x1d, 0x24];
const RED: Color = [0xe0, 0x5c, 0x66];
const MARKED: Color = [0x47, 0x27, 0x30];
const WHITE: Color = [0xf2, 0xf2, 0xf4];
const GRAY: Color = [0x9a, 0x9f, 0xad];
const YELLOW: Color = [0xe8, 0xc5, 0x72];

/// A message broken into lines for one width.
struct Layout {
    lines: Vec<(Kind, String)>,
    /// Letters in the longest line.
    columns: usize,
}

/// Break between words, and inside those that are too long.
fn wrap(text: &str, columns: usize) -> Vec<String> {
    let mut lines = vec![String::new()];
    let mut used = 0;
    for word in text.split_whitespace() {
        let mut word: Vec<char> = word.chars().collect();
        if used > 0 && used + 1 + word.len() > columns {
            lines.push(String::new());
            used = 0;
        }
        while word.len() > columns {
            let rest = word.split_off(columns);
            lines.last_mut().unwrap_or(&mut String::new()).extend(word);
            lines.push(String::new());
            word = rest;
        }
        if let Some(line) = lines.last_mut() {
            if used > 0 {
                line.push(' ');
                used += 1;
            }
            used += word.len();
            line.extend(word);
        }
    }
    lines
}

impl Layout {
    fn new(message: &Message, available: usize) -> Self {
        let columns = available.clamp(1, *COLUMNS.end());
        let mut lines = Vec::new();
        for (kind, text) in &message.0 {
            if matches!(kind, Kind::Code | Kind::Wrong) {
                // Code keeps its shape. The start of a line says the most.
                let mut line: String = text.chars().take(columns).collect();
                if text.chars().count() > columns {
                    line.pop();
                    line.push('…');
                }
                lines.push((*kind, line));
            } else {
                lines.extend(wrap(text, columns).into_iter().map(|line| (*kind, line)));
            }
        }
        let longest = lines.iter().map(|(_, l)| l.chars().count()).max();
        Self {
            columns: longest.unwrap_or(0).max(*COLUMNS.start()).min(columns),
            lines,
        }
    }

    /// Space above a line, where the kind of text changes.
    fn gap(&self, index: usize) -> f32 {
        let code = |k| matches!(k, Kind::Code | Kind::Wrong);
        match index.checked_sub(1).map(|i| self.lines[i].0) {
            Some(before) if before != self.lines[index].0 => {
                if code(before) && code(self.lines[index].0) {
                    0.
                } else {
                    GAP
                }
            }
            _ => 0.,
        }
    }

    /// In logical pixels.
    fn size(&self, cell: Cell, scale: f32) -> (u32, u32) {
        let gaps: f32 = (0..self.lines.len()).map(|i| self.gap(i)).sum();
        let width = self.columns as f32 * cell.width / scale + 2. * PADDING + ACCENT;
        let height = self.lines.len() as f32 * cell.height / scale + gaps + 2. * PADDING;
        (width.ceil() as u32, height.ceil() as u32)
    }

    fn draw(&self, fonts: &mut Fonts, size: (u32, u32), scale: f32) -> Canvas {
        let mut canvas = Canvas::new(size.0 as usize, size.1 as usize);
        let whole = Rect {
            x: 0.,
            y: 0.,
            width: size.0 as f32,
            height: size.1 as f32,
        };
        canvas.fill(whole, RED);
        let inner = Rect {
            x: (ACCENT * scale).round(),
            width: whole.width - (ACCENT * scale).round(),
            ..whole
        };
        canvas.fill(inner, BACKGROUND);
        let cell = fonts.cell(SIZE * scale);
        let left = ((ACCENT + PADDING) * scale).round();
        let mut top = PADDING * scale;
        for (index, (kind, text)) in self.lines.iter().enumerate() {
            top += self.gap(index) * scale;
            if *kind == Kind::Wrong {
                let line = Rect {
                    y: top.round(),
                    height: cell.height.round(),
                    ..inner
                };
                canvas.fill(line, MARKED);
            }
            let (face, color) = match kind {
                Kind::Place => (Face::Bold, RED),
                Kind::Message => (Face::Bold, WHITE),
                Kind::Hint => (Face::Regular, YELLOW),
                Kind::Wrong => (Face::Regular, WHITE),
                Kind::Code | Kind::Note => (Face::Regular, GRAY),
            };
            fonts.draw(
                &mut canvas,
                face,
                SIZE * scale,
                (left, (top + cell.ascent).round()),
                color,
                text,
            );
            top += cell.height;
        }
        canvas
    }
}

fn main() {
    use std::io::{IsTerminal, Write};
    let say = |text: &dyn std::fmt::Display| {
        let _ = writeln!(std::io::stderr(), "wadi-panel: {text}");
    };
    if std::env::args_os().len() > 1 || std::io::stdin().is_terminal() {
        say(&"it is started by Wadi and has no use on its own");
        std::process::exit(2);
    }
    match window::run() {
        Ok(true) => {}
        Ok(false) => std::process::exit(LOST),
        Err(error) => {
            say(&error);
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_has_kinds_and_no_control_characters() {
        let message = Message::parse("p~/a.lua:3\nmno\u{7}w\nc\tx\n?skip\n\ne> 3 | y");
        let expected = [
            (Kind::Place, "~/a.lua:3"),
            (Kind::Message, "now"),
            (Kind::Code, "    x"),
            (Kind::Wrong, "> 3 | y"),
        ];
        assert_eq!(message.0, expected.map(|(k, t)| (k, t.to_owned())));
    }

    #[test]
    fn words_wrap_and_long_ones_break() {
        assert_eq!(wrap("one two three", 7), ["one two", "three"]);
        assert_eq!(wrap("a abcdefghij b", 4), ["a", "abcd", "efgh", "ij b"]);
        assert_eq!(wrap("", 4), [""]);
        assert_eq!(wrap("äöü äöü", 3), ["äöü", "äöü"]);
    }

    #[test]
    fn code_is_cut_and_a_narrow_screen_still_has_lines() {
        let message = Message::parse(&format!("mword word\nc{}", "x".repeat(300)));
        let wide = Layout::new(&message, 500);
        assert_eq!(wide.columns, *COLUMNS.end());
        assert!(wide.lines[1].1.ends_with("x…"));
        let narrow = Layout::new(&message, 0);
        assert_eq!((narrow.columns, narrow.lines.len()), (1, 9));
    }

    #[test]
    fn a_box_holds_its_letters_at_every_scale() {
        let layout = Layout::new(&Message::parse(&format!("m{}", "x".repeat(90))), 100);
        for scale in [1., 1.25, 1.5, 1.6, 1.75, 2., 3.] {
            // As text.rs rounds it.
            let cell = Cell {
                width: (8.43_f32 * scale).round(),
                height: 20. * scale,
                ascent: 15. * scale,
            };
            let letters = 90. * cell.width + (ACCENT + PADDING) * scale;
            let width = layout.size(cell, scale).0 as f32 * scale;
            assert!(width - letters >= PADDING * scale - 1., "{scale}");
        }
    }
}
