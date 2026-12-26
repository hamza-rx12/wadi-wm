//! An opaque picture in the format that every Wayland compositor accepts.
pub type Color = [u8; 3];

#[derive(Clone, Copy)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

pub struct Canvas {
    width: usize,
    /// Blue, green, red and an unused byte.
    pub pixels: Vec<u8>,
}

impl Canvas {
    pub fn new(width: usize, height: usize) -> Self {
        Self {
            width,
            pixels: vec![0xff; width * height * 4],
        }
    }

    fn height(&self) -> usize {
        self.pixels.len() / 4 / self.width.max(1)
    }

    /// Whole pixels only.
    pub fn fill(&mut self, rect: Rect, color: Color) {
        let end = |start: f32, length: f32, limit: usize| {
            let clamp = |v: f32| (v.round().max(0.) as usize).min(limit);
            clamp(start)..clamp(start + length)
        };
        let columns = end(rect.x, rect.width, self.width);
        for y in end(rect.y, rect.height, self.height()) {
            for x in columns.clone() {
                self.blend(x, y, color, 255);
            }
        }
    }

    /// A letter, whose coverage has one byte per pixel.
    pub fn stamp(&mut self, (x, y): (i32, i32), width: usize, coverage: &[u8], color: Color) {
        for (row, line) in coverage.chunks_exact(width.max(1)).enumerate() {
            for (column, &amount) in line.iter().enumerate() {
                let at = |start: i32, offset: usize| usize::try_from(start + offset as i32);
                if let (Ok(x), Ok(y)) = (at(x, column), at(y, row))
                    && x < self.width
                    && y < self.height()
                {
                    self.blend(x, y, color, amount);
                }
            }
        }
    }

    fn blend(&mut self, x: usize, y: usize, color: Color, amount: u8) {
        let start = (y * self.width + x) * 4;
        for (old, new) in self.pixels[start..start + 3]
            .iter_mut()
            .zip(color.into_iter().rev())
        {
            let (a, b) = (u32::from(*old), u32::from(new));
            let amount = u32::from(amount);
            *old = ((a * (255 - amount) + b * amount + 127) / 255) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drawing_stops_at_the_edges() {
        let mut canvas = Canvas::new(2, 2);
        let rect = Rect {
            x: 1.,
            y: -4.,
            width: 90.,
            height: 5.,
        };
        canvas.fill(rect, [1, 2, 3]);
        assert_eq!(canvas.pixels[4..8], [3, 2, 1, 255]);
        assert_eq!(canvas.pixels[8..], [255; 8]);
        canvas.stamp((-1, 1), 2, &[255, 255, 255, 255], [9, 9, 9]);
        assert_eq!(canvas.pixels[8..], [9, 9, 9, 255, 255, 255, 255, 255]);
    }
}
