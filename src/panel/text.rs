//! Letters from the monospace font that fontconfig names.
use super::{Result, canvas::Canvas, canvas::Color};
use skrifa::{
    FontRef, GlyphId, MetadataProvider,
    instance::{LocationRef, Size},
    outline::{DrawSettings, OutlinePen},
};
use std::{
    collections::HashMap,
    fs,
    io::Read,
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use zeno::{Command as Step, Mask, PathBuilder};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Face {
    Regular,
    Bold,
}

#[derive(Clone, Copy)]
pub struct Cell {
    pub width: f32,
    pub height: f32,
    pub ascent: f32,
}

struct File {
    data: Vec<u8>,
    index: u32,
}

struct Glyph {
    left: i32,
    top: i32,
    width: usize,
    coverage: Vec<u8>,
}

pub struct Fonts {
    regular: File,
    bold: Option<File>,
    /// By the bits of the size.
    glyphs: HashMap<(Face, u32, char), Glyph>,
}

/// Font files never need more. Lists of many fonts can.
const MAX_FONT: u64 = 64 * 1024 * 1024;
const PATIENCE: Duration = Duration::from_secs(5);

/// The first run can build fontconfig's cache, but a stuck one must not stay.
fn ask_fontconfig(pattern: &str) -> Result<String> {
    let mut child = Command::new("fc-match")
        .args(["-f", "%{file}\n%{index}", pattern])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| format!("fc-match: {e}"))?;
    let end = Instant::now() + PATIENCE;
    // The short answer fits into the pipe, so waiting first cannot block it.
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() > end {
            child.kill()?;
            child.wait()?;
            return Err("fc-match does not answer".into());
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let mut answer = String::new();
    if let Some(mut output) = child.stdout.take() {
        output.read_to_string(&mut answer)?;
    }
    if !status.success() {
        return Err(format!("fc-match {status}").into());
    }
    Ok(answer)
}

fn load(pattern: &str) -> Result<File> {
    let answer = ask_fontconfig(pattern)?;
    let (path, index) = answer.split_once('\n').ok_or("no font installed")?;
    // The upper half names a variation, which Wadi does not use.
    let index = index.trim().parse::<u32>().unwrap_or(0) & 0xffff;
    let mut data = Vec::new();
    fs::File::open(path)
        .map_err(|e| format!("{path}: {e}"))?
        .take(MAX_FONT)
        .read_to_end(&mut data)?;
    FontRef::from_index(&data, index).map_err(|e| format!("{path}: {e}"))?;
    Ok(File { data, index })
}

struct Pen(Vec<Step>);

// Fonts count upwards, pictures downwards.
impl OutlinePen for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to((x, -y));
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to((x, -y));
    }
    fn quad_to(&mut self, a: f32, b: f32, x: f32, y: f32) {
        self.0.quad_to((a, -b), (x, -y));
    }
    fn curve_to(&mut self, a: f32, b: f32, c: f32, d: f32, x: f32, y: f32) {
        self.0.curve_to((a, -b), (c, -d), (x, -y));
    }
    fn close(&mut self) {
        PathBuilder::close(&mut self.0);
    }
}

fn outline(font: &FontRef<'_>, size: f32, letter: char) -> Glyph {
    let id = font.charmap().map(letter).unwrap_or(GlyphId::NOTDEF);
    let mut pen = Pen(Vec::new());
    let settings = DrawSettings::unhinted(Size::new(size), LocationRef::default());
    let drawn = (font.outline_glyphs().get(id)).is_some_and(|g| g.draw(settings, &mut pen).is_ok());
    if !drawn || pen.0.is_empty() {
        return Glyph {
            left: 0,
            top: 0,
            width: 0,
            coverage: Vec::new(),
        };
    }
    let (coverage, place) = Mask::new(&pen.0).render();
    Glyph {
        left: place.left,
        top: place.top,
        width: place.width as usize,
        coverage,
    }
}

impl Fonts {
    pub fn new() -> Result<Self> {
        Ok(Self {
            regular: load("monospace")?,
            bold: load("monospace:bold").ok(),
            glyphs: HashMap::new(),
        })
    }

    /// The space of one letter in pixels. Whole columns keep the strokes sharp, so
    /// a size has to come from these and never from another scale.
    pub fn cell(&self, size: f32) -> Cell {
        let Ok(font) = FontRef::from_index(&self.regular.data, self.regular.index) else {
            return Cell {
                width: size / 2.,
                height: size,
                ascent: size,
            };
        };
        let (size, normal) = (Size::new(size), LocationRef::default());
        let metrics = font.metrics(size, normal);
        let zero = font.charmap().map('0').unwrap_or(GlyphId::NOTDEF);
        let width = font.glyph_metrics(size, normal).advance_width(zero);
        Cell {
            width: width.unwrap_or(metrics.ascent / 2.).round().max(1.),
            height: (metrics.ascent - metrics.descent + metrics.leading) * 1.1,
            ascent: metrics.ascent * 1.05,
        }
    }

    pub fn draw(
        &mut self,
        canvas: &mut Canvas,
        face: Face,
        size: f32,
        (x, y): (f32, f32),
        color: Color,
        text: &str,
    ) {
        let width = self.cell(size).width;
        let file = match (face, &self.bold) {
            (Face::Bold, Some(bold)) => bold,
            _ => &self.regular,
        };
        let Ok(font) = FontRef::from_index(&file.data, file.index) else {
            return;
        };
        for (column, letter) in text.chars().enumerate() {
            let glyph = self
                .glyphs
                .entry((face, size.to_bits(), letter))
                .or_insert_with(|| outline(&font, size, letter));
            if glyph.width > 0 {
                let left = (x + column as f32 * width) as i32 + glyph.left;
                let top = y as i32 + glyph.top;
                canvas.stamp((left, top), glyph.width, &glyph.coverage, color);
            }
        }
    }
}
