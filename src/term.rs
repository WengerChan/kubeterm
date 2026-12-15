//! The terminal model: bytes in, a grid of cells out.
//!
//! `alacritty_terminal` does the VT parsing and keeps the screen and scrollback.
//! This module is the seam: the session feeds bytes, the canvas asks for the visible
//! rows and paints them. Nothing above here knows about escape sequences; nothing
//! below knows about windows or gadgets.
//!
//! The reply channel exists because a terminal has to answer some queries (device
//! attributes, cursor position) and those answers belong back on the pty.

use std::sync::mpsc::Sender;

use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::grid::Scroll;
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::{Config, Term};
use alacritty_terminal::vte::ansi::{Color, Processor};

/// One cell of the visible screen: the character and what it is painted with.
#[derive(Clone, Copy, PartialEq)]
pub struct CellData {
    pub ch: char,
    pub fg: Color,
    pub bg: Color,
    pub flags: Flags,
}

struct Screen {
    cols: usize,
    rows: usize,
    history: usize,
}

impl Dimensions for Screen {
    fn total_lines(&self) -> usize {
        self.rows + self.history
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn columns(&self) -> usize {
        self.cols
    }
    fn history_size(&self) -> usize {
        self.history
    }
}

/// Sends the terminal's answers (DSR, DA, ...) back to the pty.
struct Reply(Sender<Vec<u8>>);

impl EventListener for Reply {
    fn send_event(&self, event: Event) {
        if let Event::PtyWrite(text) = event {
            let _ = self.0.send(text.into_bytes());
        }
    }
}

pub struct Terminal {
    term: Term<Reply>,
    parser: Processor,
    cols: usize,
    rows: usize,
}

impl Terminal {
    pub fn new(cols: usize, rows: usize, reply: Sender<Vec<u8>>) -> Terminal {
        let screen = Screen {
            cols,
            rows,
            history: 10_000,
        };
        let term = Term::new(Config::default(), &screen, Reply(reply));
        Terminal {
            term,
            parser: Processor::new(),
            cols,
            rows,
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        self.parser.advance(&mut self.term, bytes);
        // New output means the user wants to see the tail again, not stay parked in
        // the scrollback.
        let offset = self.term.grid().display_offset();
        if offset > 0 {
            self.term.scroll_display(Scroll::Delta(-(offset as i32)));
        }
        // Damage is not consumed here; the caller asks for the whole screen when it
        // repaints (a row-level damage pass is the next optimisation, spike P3).
        self.term.reset_damage();
    }

    /// Mouse wheel: positive scrolls back into the history.
    pub fn scroll(&mut self, lines: isize) {
        self.term.scroll_display(Scroll::Delta(lines as i32));
    }

    pub fn resize(&mut self, cols: usize, rows: usize) {
        self.cols = cols;
        self.rows = rows;
        self.term.resize(Screen {
            cols,
            rows,
            history: 10_000,
        });
    }

    pub fn cols(&self) -> usize {
        self.cols
    }

    pub fn rows(&self) -> usize {
        self.rows
    }

    /// The visible screen, row by row. A wide character owns its first cell; the
    /// following cell is a spacer and is returned as a blank so a renderer that
    /// skips it still lands on the right column.
    pub fn snapshot(&self, out: &mut Vec<Vec<CellData>>) {
        out.clear();
        out.resize_with(self.rows, Vec::new);
        for indexed in self.term.grid().display_iter() {
            let row = indexed.point.line.0;
            if row < 0 || row as usize >= self.rows {
                continue;
            }
            let cell: &Cell = indexed.cell;
            let flags = cell.flags;
            let ch = if flags.contains(Flags::WIDE_CHAR_SPACER) {
                ' '
            } else {
                cell.c
            };
            out[row as usize].push(CellData {
                ch,
                fg: cell.fg,
                bg: cell.bg,
                flags,
            });
        }
        for row in out.iter_mut() {
            row.resize(
                self.cols,
                CellData {
                    ch: ' ',
                    fg: Color::Named(alacritty_terminal::vte::ansi::NamedColor::Foreground),
                    bg: Color::Named(alacritty_terminal::vte::ansi::NamedColor::Background),
                    flags: Flags::empty(),
                },
            );
        }
    }

    /// Where the cursor is, in screen cells.
    pub fn cursor(&self) -> (usize, usize) {
        let point = self.term.grid().cursor.point;
        (point.column.0, point.line.0.max(0) as usize)
    }

    /// Whether the cursor is visible (a program can hide it with DECTCEM).
    pub fn cursor_visible(&self) -> bool {
        self.term.grid().cursor.point.line >= 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn terminal(cols: usize, rows: usize) -> (Terminal, std::sync::mpsc::Receiver<Vec<u8>>) {
        let (reply, rx) = std::sync::mpsc::channel();
        (Terminal::new(cols, rows, reply), rx)
    }

    fn line(cells: &[CellData]) -> String {
        cells
            .iter()
            .map(|cell| cell.ch)
            .collect::<String>()
            .trim_end()
            .to_string()
    }

    #[test]
    fn feeding_bytes_fills_the_grid() {
        let (mut term, _rx) = terminal(20, 4);
        term.feed(b"hello\r\nworld");
        let mut rows = Vec::new();
        term.snapshot(&mut rows);
        assert_eq!(line(&rows[0]), "hello");
        assert_eq!(line(&rows[1]), "world");
    }

    #[test]
    fn a_wide_character_owns_two_cells() {
        let (mut term, _rx) = terminal(10, 2);
        term.feed("中文".as_bytes());
        let mut rows = Vec::new();
        term.snapshot(&mut rows);
        assert_eq!(rows[0][0].ch, '中');
        assert_eq!(rows[0][1].ch, ' ');
        assert_eq!(rows[0][2].ch, '文');
    }

    #[test]
    fn colors_reach_the_cells() {
        use alacritty_terminal::vte::ansi::Color;
        let (mut term, _rx) = terminal(10, 2);
        term.feed(b"\x1b[31mred\x1b[0m ok");
        let mut rows = Vec::new();
        term.snapshot(&mut rows);
        assert!(matches!(rows[0][0].fg, Color::Named(_)));
        assert_ne!(rows[0][0].fg, rows[0][4].fg);
    }

    #[test]
    fn the_terminal_answers_a_cursor_position_query_through_the_channel() {
        let (mut term, rx) = terminal(10, 4);
        term.feed(b"\x1b[6n");
        let answer = rx.try_recv().expect("a reply on the channel");
        assert_eq!(String::from_utf8_lossy(&answer), "\x1b[1;1R");
    }
}
