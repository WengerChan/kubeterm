//! The terminal's own canvas: a screen of cells the terminal owns, so a scroll
//! moves pixels instead of repainting every glyph.
//!
//! A full repaint of 200x50 cells costs ~18 ms on the target machine (measured, see
//! SPIKE.md). Scrolling is the common case -- `kubectl logs -f` appends one line at a
//! time -- and all that really changed is that every row moved up. So keep the
//! rendered screen here and, on a new line, memmove the rows up and draw only the
//! new row. The rest of the frame is one blit of this canvas onto the window.
//!
//! Glyphs come from fontdue, rasterised once per (char, size) and cached. The font
//! is the Hack that egui embeds, so the probe needs no font file of its own.

use std::collections::HashMap;

use fontdue::{Font, FontSettings, Metrics};

pub struct Terminal {
    font: Font,
    px: f32,
    pub cell_w: usize,
    pub cell_h: usize,
    ascent: f32,
    pub width: usize,
    pub height: usize,
    pub rows: usize,
    pub cols: usize,
    canvas: Vec<[u8; 4]>,
    glyphs: HashMap<char, (Metrics, Vec<u8>)>,
    bg: [u8; 4],
    fg: [u8; 4],
}

impl Terminal {
    /// `rows` rows at `px` sized to fit `width` x `height`.
    pub fn new(width: usize, height: usize, font: &[u8], px: f32) -> Terminal {
        let font = Font::from_bytes(font, FontSettings::default()).expect("embedded font");
        let probe_metrics = font.metrics('M', px);
        let cell_w = probe_metrics.advance_width.max(1.0).round() as usize;
        let line = font
            .horizontal_line_metrics(px)
            .unwrap_or(fontdue::LineMetrics {
                ascent: px,
                descent: -px * 0.2,
                line_gap: 0.0,
                new_line_size: px * 1.2,
            });
        let cell_h = (line.ascent - line.descent + line.line_gap).ceil() as usize;
        let rows = (height / cell_h).max(1);
        let cols = (width / cell_w).max(1);
        Terminal {
            font,
            px,
            cell_w,
            cell_h,
            ascent: line.ascent,
            width,
            height,
            rows,
            cols,
            canvas: vec![[0, 0, 0, 0]; width * height],
            glyphs: HashMap::new(),
            bg: [12, 12, 14, 255],
            fg: [210, 210, 210, 255],
        }
    }

    pub fn pixels(&self) -> &[[u8; 4]] {
        &self.canvas
    }

    fn fill_row(&mut self, row: usize) {
        if row >= self.rows {
            return;
        }
        let y0 = row * self.cell_h;
        let y1 = ((row + 1) * self.cell_h).min(self.height);
        for y in y0..y1 {
            let line = &mut self.canvas[y * self.width..(y + 1) * self.width];
            for px in line {
                *px = self.bg;
            }
        }
    }

    /// Moves the drawn screen up one row and clears the bottom one. This is the
    /// whole scroll optimisation: `memmove` of a few hundred kilobytes instead of
    /// rasterising every cell again.
    pub fn scroll_up(&mut self) {
        if self.rows == 0 {
            return;
        }
        let shift = self.cell_h * self.width;
        if shift < self.canvas.len() {
            self.canvas.copy_within(shift.., 0);
        }
        self.fill_row(self.rows - 1);
    }

    /// Draws one row of text starting at cell 0. `colors` is one RGB per section of
    /// the line; the probe only needs "dim prefix / coloured level / body", but the
    /// signature is per-cell so a real terminal can colour cells independently.
    pub fn draw_row(&mut self, row: usize, text: &str, colors: &[(usize, [u8; 3])]) {
        if row >= self.rows {
            return;
        }
        self.fill_row(row);
        let baseline = row * self.cell_h + self.ascent as usize;
        let mut col = 0usize;
        for (index, ch) in text.chars().enumerate() {
            if col >= self.cols {
                break;
            }
            let color = colors
                .iter()
                .rev()
                .find(|(from, _)| *from <= index)
                .map(|(_, rgb)| *rgb)
                .unwrap_or([self.fg[0], self.fg[1], self.fg[2]]);
            let (metrics, bitmap) = self.glyph(ch);
            // fontdue's ymin is the distance from the baseline up to the bottom of
            // the bitmap; top = baseline - ymin - height.
            let x0 = col as i32 * self.cell_w as i32 + metrics.xmin;
            let y0 = baseline as i32 - metrics.ymin - metrics.height as i32;
            for gy in 0..metrics.height {
                let y = y0 + gy as i32;
                if y < 0 || y >= self.height as i32 {
                    continue;
                }
                for gx in 0..metrics.width {
                    let coverage = bitmap[gy * metrics.width + gx];
                    if coverage == 0 {
                        continue;
                    }
                    let x = x0 + gx as i32;
                    if x < 0 || x >= self.width as i32 {
                        continue;
                    }
                    let dst = &mut self.canvas[y as usize * self.width + x as usize];
                    let a = coverage as u32;
                    let inv = 255 - a;
                    for channel in 0..3 {
                        dst[channel] =
                            ((dst[channel] as u32 * inv + color[channel] as u32 * a) / 255) as u8;
                    }
                    dst[3] = 255;
                }
            }
            // A wide (CJK) char takes two cells; fontdue reports its advance, but a
            // terminal lays it out on the cell grid, so round up to whole cells.
            let cells = ((metrics.advance_width / self.cell_w as f32).round() as usize).max(1);
            col += cells;
        }
    }

    fn glyph(&mut self, ch: char) -> (Metrics, Vec<u8>) {
        if !self.glyphs.contains_key(&ch) {
            let (metrics, bitmap) = self.font.rasterize(ch, self.px);
            self.glyphs.insert(ch, (metrics, bitmap));
        }
        let (metrics, bitmap) = self.glyphs.get(&ch).expect("inserted above");
        // Cloned: the caller paints into the canvas while reading the bitmap, and a
        // glyph bitmap is a few hundred bytes; the rasterise itself is cached.
        (*metrics, bitmap.clone())
    }
}
