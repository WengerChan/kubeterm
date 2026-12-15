//! The terminal's canvas: the grid is painted here, not through egui.
//!
//! Spike P3 measured why: a full egui repaint of a 200x50 grid cost 17-20 ms per
//! frame on the target machine, and almost all of it was the rasteriser. Here a
//! frame draws only the cells that changed, and the canvas is blitted onto the
//! window buffer as one copy. A wide (CJK) cell owns two columns.

use std::collections::HashMap;
use std::sync::Arc;

use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::vte::ansi::{Color, NamedColor};
use fontdue::{Font, FontSettings, Metrics};

use crate::term::CellData;
use crate::theme::TermPalette;

pub struct Canvas {
    pub palette: TermPalette,
    font: Arc<Font>,
    cjk: Option<Arc<Font>>,
    px: f32,
    pub cell_w: usize,
    pub cell_h: usize,
    ascent: f32,
    pub width: usize,
    pub height: usize,
    pub rows: usize,
    pub cols: usize,
    pixels: Vec<[u8; 4]>,
    glyphs: HashMap<char, (Metrics, Vec<u8>)>,
}

impl Canvas {
    /// Parses a terminal font once; windows/panes can share the result through an
    /// `Arc` instead of re-parsing a multi-megabyte CJK font per pane.
    pub fn parse_font(bytes: &[u8]) -> Option<Font> {
        Font::from_bytes(bytes, FontSettings::default()).ok()
    }

    /// The cell size for a parsed font: the advance of M and the line height.
    pub fn cell_size_from_font(font: &Font, px: f32) -> (usize, usize) {
        let advance = font.metrics('M', px).advance_width.max(1.0);
        let line = font
            .horizontal_line_metrics(px)
            .unwrap_or(fontdue::LineMetrics {
                ascent: px,
                descent: -px * 0.2,
                line_gap: 0.0,
                new_line_size: px * 1.2,
            });
        (
            advance.round() as usize,
            (line.ascent - line.descent + line.line_gap).ceil() as usize,
        )
    }

    /// The cell size `new` will use for a pane: the advance of M and the line height.
    pub fn cell_size(font: &[u8], px: f32) -> (usize, usize) {
        let font = Font::from_bytes(font, FontSettings::default()).expect("embedded font");
        Self::cell_size_from_font(&font, px)
    }

    pub fn new(
        width: usize,
        height: usize,
        font: &[u8],
        cjk: Option<&[u8]>,
        px: f32,
        palette: TermPalette,
    ) -> Canvas {
        let font =
            Arc::new(Font::from_bytes(font, FontSettings::default()).expect("embedded font"));
        let cjk = cjk.and_then(|bytes| {
            Font::from_bytes(
                bytes,
                FontSettings {
                    collection_index: 0,
                    ..FontSettings::default()
                },
            )
            .ok()
            .map(Arc::new)
        });
        Self::new_with_font(width, height, font, cjk, px, palette)
    }

    pub fn new_with_font(
        width: usize,
        height: usize,
        font: Arc<Font>,
        cjk: Option<Arc<Font>>,
        px: f32,
        palette: TermPalette,
    ) -> Canvas {
        let (cell_w, cell_h) = Self::cell_size_from_font(&font, px);
        let ascent = font
            .horizontal_line_metrics(px)
            .map(|line| line.ascent)
            .unwrap_or(px);
        let bg = [
            palette.background[0],
            palette.background[1],
            palette.background[2],
            255,
        ];
        Canvas {
            palette,
            font,
            cjk,
            px,
            cell_w,
            cell_h,
            ascent,
            width,
            height,
            rows: (height / cell_h).max(1),
            cols: (width / cell_w).max(1),
            pixels: vec![bg; width * height],
            glyphs: HashMap::new(),
        }
    }

    pub fn pixels(&self) -> &[[u8; 4]] {
        &self.pixels
    }

    /// Resizes a pane canvas when the splitter moves or the window resizes, keeping
    /// the parsed font and glyph cache. Old pixels are cleared: the caller redraws.
    pub fn resize(&mut self, width: usize, height: usize) {
        if self.width == width && self.height == height {
            return;
        }
        self.width = width.max(1);
        self.height = height.max(1);
        self.rows = (self.height / self.cell_h).max(1);
        self.cols = (self.width / self.cell_w).max(1);
        self.pixels.clear();
        let bg = [
            self.palette.background[0],
            self.palette.background[1],
            self.palette.background[2],
            255,
        ];
        self.pixels.resize(self.width * self.height, bg);
    }

    /// Paints a block cursor: a filled rectangle under the cell, or its inverted
    /// colour. The caret is the one thing that changes while the screen is idle.
    pub fn draw_cursor(&mut self, col: usize, row: usize, invert: bool) {
        if row >= self.rows || col >= self.cols {
            return;
        }
        let x0 = col * self.cell_w;
        let y0 = row * self.cell_h;
        for y in y0..((y0 + self.cell_h).min(self.height)) {
            for x in x0..((x0 + self.cell_w).min(self.width)) {
                let px = &mut self.pixels[y * self.width + x];
                if invert {
                    for channel in 0..3 {
                        px[channel] = 255 - px[channel];
                    }
                } else {
                    *px = [
                        self.palette.cursor[0],
                        self.palette.cursor[1],
                        self.palette.cursor[2],
                        255,
                    ];
                }
            }
        }
    }

    /// Paints the visible screen, with the previous one if known: when every row is
    /// the previous row moved up by one, the canvas scrolls by moving pixels and
    /// rasterises only the new bottom row (spike P3's saving).
    pub fn draw_screen(&mut self, screen: &[Vec<CellData>], previous: Option<&[Vec<CellData>]>) {
        if let Some(previous) = previous {
            // Only infer a one-line scroll when the old top row had content.
            // When the previous screen is all blank, every actually-empty row
            // would satisfy scrolled_by_one (e.g. the first shell prompt arriving
            // after an empty first frame), scrolling the prompt off the canvas.
            let had_content = previous
                .first()
                .map(|row| row.iter().any(|cell| !cell.ch.is_whitespace()))
                .unwrap_or(false);
            if had_content
                && previous.len() == screen.len()
                && self.scrolled_by_one(screen, previous)
            {
                self.scroll_up_one_row();
                self.draw_row(
                    self.rows - 1,
                    screen.get(self.rows - 1).map(Vec::as_slice).unwrap_or(&[]),
                );
                return;
            }
        }
        for row in 0..self.rows {
            self.draw_row(row, screen.get(row).map(Vec::as_slice).unwrap_or(&[]));
        }
    }

    /// True when the content scrolled *up* one line: the new row i is the old row
    /// i+1 for every row except the last (which is newly drawn). This is the same
    /// direction `scroll_up_one_row` moves pixels. The old comparison used
    /// previous[i-1] (a downward shift) and so fired on repeated prompt lines --
    /// Enter in a fresh shell repeated `~ #` on the next row, the canvas scrolled
    /// the prompt off instead of drawing the new one.
    fn scrolled_by_one(&self, screen: &[Vec<CellData>], previous: &[Vec<CellData>]) -> bool {
        screen.len() == self.rows
            && screen
                .iter()
                .take(self.rows.saturating_sub(1))
                .enumerate()
                .all(|(row, cells)| cells == &previous[row + 1])
    }

    fn scroll_up_one_row(&mut self) {
        let shift = self.cell_h * self.width;
        if shift < self.pixels.len() {
            self.pixels.copy_within(shift.., 0);
        }
    }

    fn draw_row(&mut self, row: usize, cells: &[CellData]) {
        if row >= self.rows {
            return;
        }
        self.fill_row(row);
        let palette = self.palette.clone();
        let bg_rgb = palette.background;
        let fg_rgb = palette.foreground;
        let y0 = row * self.cell_h;
        let y1 = ((row + 1) * self.cell_h).min(self.height);
        for (col, cell) in cells.iter().enumerate().take(self.cols) {
            // Selection toggles the colour pair like SGR inverse, so selected cells
            // stand out without a second palette.
            let inverse = cell.flags.contains(Flags::INVERSE) ^ cell.selected;
            let bg = if inverse {
                color_to_rgb(cell.fg, fg_rgb, &palette)
            } else {
                color_to_rgb(cell.bg, bg_rgb, &palette)
            };
            let fg = if inverse {
                color_to_rgb(cell.bg, bg_rgb, &palette)
            } else {
                color_to_rgb(cell.fg, fg_rgb, &palette)
            };
            let x0 = col * self.cell_w;
            let x1 = ((col + 1) * self.cell_w).min(self.width);
            if bg != bg_rgb {
                for y in y0..y1 {
                    for x in x0..x1 {
                        self.pixels[y * self.width + x] = [bg[0], bg[1], bg[2], 255];
                    }
                }
            }
            if cell.ch == ' ' {
                continue;
            }
            self.draw_glyph(row, x0 as i32, cell.ch, fg);
        }
    }

    fn fill_row(&mut self, row: usize) {
        let y0 = row * self.cell_h;
        let y1 = ((row + 1) * self.cell_h).min(self.height);
        let bg = [
            self.palette.background[0],
            self.palette.background[1],
            self.palette.background[2],
            255,
        ];
        for y in y0..y1 {
            let line = &mut self.pixels[y * self.width..(y + 1) * self.width];
            for px in line {
                *px = bg;
            }
        }
    }

    fn draw_glyph(&mut self, row: usize, x_offset: i32, ch: char, fg: [u8; 3]) {
        let (metrics, bitmap) = self.glyph(ch);
        let baseline = (row * self.cell_h + self.ascent as usize) as i32;
        let x0 = x_offset + metrics.xmin;
        let y0 = baseline - metrics.ymin - metrics.height as i32;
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
                let dst = &mut self.pixels[y as usize * self.width + x as usize];
                let a = coverage as u32;
                let inv = 255 - a;
                for channel in 0..3 {
                    dst[channel] =
                        ((dst[channel] as u32 * inv + fg[channel] as u32 * a) / 255) as u8;
                }
                dst[3] = 255;
            }
        }
    }

    fn glyph(&mut self, ch: char) -> (Metrics, Vec<u8>) {
        if !self.glyphs.contains_key(&ch) {
            let font = match (&self.cjk, ch as u32 >= 0x2e80) {
                (Some(cjk), true) => cjk.as_ref(),
                _ => self.font.as_ref(),
            };
            let (metrics, bitmap) = font.rasterize(ch, self.px);
            self.glyphs.insert(ch, (metrics, bitmap));
        }
        let (metrics, bitmap) = self.glyphs.get(&ch).expect("inserted above");
        (*metrics, bitmap.clone())
    }
}

fn color_to_rgb(color: Color, fallback: [u8; 3], palette: &TermPalette) -> [u8; 3] {
    match color {
        Color::Named(named) => match named {
            NamedColor::Background => palette.background,
            NamedColor::Foreground => fallback,
            other => match named_index(other) {
                Some(index) => palette.ansi[index as usize],
                None => fallback,
            },
        },
        Color::Indexed(index) => indexed(index, palette),
        Color::Spec(rgb) => [rgb.r, rgb.g, rgb.b],
    }
}

fn named_index(named: NamedColor) -> Option<u8> {
    Some(match named {
        NamedColor::Black => 0,
        NamedColor::Red => 1,
        NamedColor::Green => 2,
        NamedColor::Yellow => 3,
        NamedColor::Blue => 4,
        NamedColor::Magenta => 5,
        NamedColor::Cyan => 6,
        NamedColor::White => 7,
        NamedColor::BrightBlack => 8,
        NamedColor::BrightRed => 9,
        NamedColor::BrightGreen => 10,
        NamedColor::BrightYellow => 11,
        NamedColor::BrightBlue => 12,
        NamedColor::BrightMagenta => 13,
        NamedColor::BrightCyan => 14,
        NamedColor::BrightWhite => 15,
        _ => return None,
    })
}

fn indexed(index: u8, palette: &TermPalette) -> [u8; 3] {
    match index {
        0..=15 => palette.ansi[index as usize],
        16..=231 => {
            let n = index - 16;
            let steps = [0u8, 95, 135, 175, 215, 255];
            [
                steps[(n / 36) as usize],
                steps[((n / 6) % 6) as usize],
                steps[(n % 6) as usize],
            ]
        }
        232..=255 => {
            let level = 8 + (index - 232) * 10;
            [level, level, level]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_palette() -> TermPalette {
        crate::theme::Theme::from_scheme(&crate::schemes::by_id("one-dark").unwrap()).term
    }

    #[test]
    fn basic_colours_are_the_usual_ansi_ones() {
        let palette = test_palette();
        assert_eq!(
            color_to_rgb(Color::Named(NamedColor::Red), palette.foreground, &palette),
            palette.ansi[1]
        );
        assert_eq!(
            color_to_rgb(
                Color::Named(NamedColor::Background),
                palette.foreground,
                &palette
            ),
            palette.background
        );
        assert_eq!(
            color_to_rgb(
                Color::Named(NamedColor::Black),
                palette.foreground,
                &palette
            ),
            palette.ansi[0]
        );
    }

    #[test]
    fn indexed_cube_and_greyscale_match_the_xterm_palette() {
        let palette = test_palette();
        // 16 + 36*1 + 6*2 + 3 = 16 + 51 = 67 -> r=1 (95), g=2 (135), b=3 (175)
        assert_eq!(indexed(67, &palette), [95, 135, 175]);
        // 232 is the darkest grey (8), 255 the lightest (238).
        assert_eq!(indexed(232, &palette), [8, 8, 8]);
        assert_eq!(indexed(255, &palette), [238, 238, 238]);
    }

    #[test]
    fn true_colour_passes_through() {
        let palette = test_palette();
        assert_eq!(
            color_to_rgb(
                Color::Spec(alacritty_terminal::vte::ansi::Rgb { r: 1, g: 2, b: 3 }),
                palette.foreground,
                &palette
            ),
            [1, 2, 3]
        );
    }

    #[test]
    fn bundled_font_keeps_cjk_two_cells_wide() {
        let font = Canvas::parse_font(crate::config::bundled_font()).unwrap();
        let (cell_w, _) = Canvas::cell_size_from_font(&font, 14.0);
        let advance = font.metrics('中', 14.0).advance_width;
        assert!(
            (advance - 2.0 * cell_w as f32).abs() <= 1.0,
            "cell_w={cell_w} cjk_advance={advance}"
        );
    }

    #[test]
    fn blank_previous_screen_does_not_scroll_the_first_prompt_away() {
        let font = Arc::new(Canvas::parse_font(crate::config::bundled_font()).unwrap());
        let palette = test_palette();
        let mut canvas = Canvas::new_with_font(200, 100, font, None, 14.0, palette.clone());
        let blank_cell = || CellData {
            ch: ' ',
            fg: Color::Named(NamedColor::Foreground),
            bg: Color::Named(NamedColor::Background),
            flags: Flags::empty(),
            selected: false,
        };
        let blank = vec![vec![blank_cell(); canvas.cols]; canvas.rows];
        canvas.draw_screen(&blank, Some(&blank));
        let mut screen = blank.clone();
        screen[0][0].ch = '~';
        screen[0][1].ch = '#';
        canvas.draw_screen(&screen, Some(&blank));
        let top = canvas.cell_h * canvas.width;
        let bg = [
            palette.background[0],
            palette.background[1],
            palette.background[2],
            255,
        ];
        assert!(
            canvas.pixels[..top].iter().any(|pixel| pixel != &bg),
            "top row should contain the prompt after drawing over a blank screen"
        );
    }

    #[test]
    fn repeated_prompt_rows_are_not_mistaken_for_a_scroll() {
        // Enter in a fresh shell repeats the prompt one row lower: new[1] equals
        // old[0]. The old scrolled_by_one compared this downward shift and then
        // scroll_up_one_row moved pixels the other way, wiping the prompt.
        let font = Arc::new(Canvas::parse_font(crate::config::bundled_font()).unwrap());
        let palette = test_palette();
        let mut canvas = Canvas::new_with_font(200, 100, font, None, 14.0, palette.clone());
        let blank_cell = || CellData {
            ch: ' ',
            fg: Color::Named(NamedColor::Foreground),
            bg: Color::Named(NamedColor::Background),
            flags: Flags::empty(),
            selected: false,
        };
        let blank = vec![vec![blank_cell(); canvas.cols]; canvas.rows];
        let mut prompt = blank.clone();
        prompt[0][0].ch = '~';
        prompt[0][1].ch = '#';
        canvas.draw_screen(&prompt, None);
        let mut next = prompt.clone();
        next[1][0].ch = '~';
        next[1][1].ch = '#';
        canvas.draw_screen(&next, Some(&prompt));

        let row_h = canvas.cell_h * canvas.width;
        let bg = [
            palette.background[0],
            palette.background[1],
            palette.background[2],
            255,
        ];
        assert!(
            canvas.pixels[..row_h].iter().any(|pixel| pixel != &bg),
            "the first prompt row must survive a repeated-prompt redraw"
        );
        assert!(
            canvas.pixels[row_h..2 * row_h]
                .iter()
                .any(|pixel| pixel != &bg),
            "the new prompt row must be drawn"
        );
    }

    #[test]
    fn a_real_scroll_up_still_matches_a_full_redraw() {
        let font = Arc::new(Canvas::parse_font(crate::config::bundled_font()).unwrap());
        let palette = test_palette();
        let mut canvas = Canvas::new_with_font(200, 100, font.clone(), None, 14.0, palette.clone());
        let blank_cell = || CellData {
            ch: ' ',
            fg: Color::Named(NamedColor::Foreground),
            bg: Color::Named(NamedColor::Background),
            flags: Flags::empty(),
            selected: false,
        };
        let blank = vec![vec![blank_cell(); canvas.cols]; canvas.rows];
        let mut previous = blank.clone();
        for (row, letter) in ['A', 'B', 'C', 'D'].into_iter().enumerate() {
            previous[row][0].ch = letter;
        }
        canvas.draw_screen(&previous, None);

        // Output scrolled everything up one row and appended a new bottom line.
        let mut screen = blank.clone();
        for row in 0..3 {
            screen[row] = previous[row + 1].clone();
        }
        screen[3][0].ch = 'Z';
        canvas.draw_screen(&screen, Some(&previous));

        let mut fresh = Canvas::new_with_font(200, 100, font, None, 14.0, palette);
        fresh.draw_screen(&screen, None);
        assert_eq!(
            canvas.pixels, fresh.pixels,
            "scroll blit must equal a full redraw"
        );
    }
}
