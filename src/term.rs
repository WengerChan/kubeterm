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
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::vte::ansi::{Color, Processor};

/// One cell of the visible screen: the character and what it is painted with.
#[derive(Clone, Copy, PartialEq)]
pub struct CellData {
    pub ch: char,
    pub fg: Color,
    pub bg: Color,
    pub flags: Flags,
    pub selected: bool,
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

    /// The scrollback size and the current display offset (0 = tail, history = top).
    pub fn scrollback(&self) -> (usize, usize) {
        let grid = self.term.grid();
        (grid.history_size(), grid.display_offset())
    }

    /// Moves the view to an absolute scrollback offset; returns whether it changed.
    pub fn scroll_to(&mut self, offset: usize) -> bool {
        let (history, current) = self.scrollback();
        let target = offset.min(history);
        if target == current {
            return false;
        }
        let delta = target as i32 - current as i32;
        self.term.scroll_display(Scroll::Delta(delta));
        true
    }

    /// Converts a visible cell to a grid point that stays anchored while the view
    /// scrolls. The line is negative in the scrollback, exactly as alacritty stores it.
    pub fn point_at(&self, viewport_row: usize, col: usize) -> (i32, usize) {
        let offset = self.term.grid().display_offset() as i32;
        let col = col.min(self.cols.saturating_sub(1));
        (viewport_row as i32 - offset, col)
    }

    /// Selects the inclusive range between two grid points (either order).
    pub fn select_range(&mut self, a: (i32, usize), b: (i32, usize)) {
        // A simple selection is ordered: start Side::Left includes its cell, end
        // Side::Right includes its cell. Normalize so dragging backwards works.
        let (start, end) = if a <= b { (a, b) } else { (b, a) };
        let start_col = Column(start.1.min(self.cols.saturating_sub(1)));
        let end_col = Column(end.1.min(self.cols.saturating_sub(1)));
        let mut selection = Selection::new(
            SelectionType::Simple,
            Point::new(Line(start.0), start_col),
            Side::Left,
        );
        selection.update(Point::new(Line(end.0), end_col), Side::Right);
        self.term.selection = Some(selection);
    }

    /// Double-click: expand to the word/semantic run around this cell.
    pub fn select_word(&mut self, viewport_row: usize, col: usize) {
        let (line, col) = self.point_at(viewport_row, col);
        let point = Point::new(Line(line), Column(col));
        self.term.selection = Some(Selection::new(SelectionType::Semantic, point, Side::Left));
    }

    /// Triple-click: expand to the whole line (including wrapped continuations).
    pub fn select_line(&mut self, viewport_row: usize, col: usize) {
        let (line, col) = self.point_at(viewport_row, col);
        let point = Point::new(Line(line), Column(col));
        self.term.selection = Some(Selection::new(SelectionType::Lines, point, Side::Left));
    }

    pub fn clear_selection(&mut self) {
        self.term.selection = None;
    }

    pub fn selection_text(&self) -> Option<String> {
        self.term.selection_to_string()
    }

    pub fn bracketed_paste(&self) -> bool {
        self.term.mode().contains(TermMode::BRACKETED_PASTE)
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
        let offset = self.term.grid().display_offset() as i32;
        let selection = self
            .term
            .selection
            .as_ref()
            .and_then(|selection| selection.to_range(&self.term));
        for indexed in self.term.grid().display_iter() {
            // display_iter yields real grid lines (negative in scrollback); the
            // viewport row is the line shifted by the current scroll offset.
            let row = indexed.point.line.0 + offset;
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
            let selected = selection
                .as_ref()
                .map(|range| range.contains(indexed.point))
                .unwrap_or(false);
            out[row as usize].push(CellData {
                ch,
                fg: cell.fg,
                bg: cell.bg,
                flags,
                selected,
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
                    selected: false,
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
    fn snapshot_shows_scrollback_at_the_requested_offset() {
        let (mut term, _rx) = terminal(10, 3);
        term.feed(b"a\r\nb\r\nc\r\nd\r\ne");
        let mut rows = Vec::new();
        term.snapshot(&mut rows);
        assert_eq!(line(&rows[0]), "c");
        assert_eq!(line(&rows[2]), "e");
        assert_eq!(term.scrollback(), (2, 0));
        assert!(term.scroll_to(2));
        term.snapshot(&mut rows);
        assert_eq!(line(&rows[0]), "a");
        assert_eq!(line(&rows[2]), "c");
        assert!(term.scroll_to(0));
        term.snapshot(&mut rows);
        assert_eq!(line(&rows[0]), "c");
    }

    #[test]
    fn selecting_cells_marks_them_and_returns_the_text() {
        let (mut term, _rx) = terminal(10, 2);
        term.feed(b"hello\r\nworld");
        let start = term.point_at(0, 0);
        let end = term.point_at(0, 4);
        term.select_range(start, end);
        assert_eq!(term.selection_text().as_deref(), Some("hello"));
        // Dragging backwards gives the same selection.
        term.select_range(end, start);
        assert_eq!(term.selection_text().as_deref(), Some("hello"));
        let mut rows = Vec::new();
        term.snapshot(&mut rows);
        assert!(rows[0][0].selected);
        assert!(rows[0][4].selected);
        assert!(!rows[0][5].selected);
        assert!(!rows[1][0].selected);
        term.clear_selection();
        assert_eq!(term.selection_text(), None);
    }

    #[test]
    fn selection_anchors_follow_scrollback_lines() {
        let (mut term, _rx) = terminal(10, 3);
        term.feed(b"a\r\nb\r\nc\r\nd\r\ne");
        // Select the top visible line ("c"), then scroll to the top: the selection
        // is anchored to the grid line, not the viewport row.
        let start = term.point_at(0, 0);
        let end = term.point_at(0, 0);
        term.select_range(start, end);
        term.scroll_to(2);
        let mut rows = Vec::new();
        term.snapshot(&mut rows);
        assert!(!rows[0][0].selected);
        assert!(rows[2][0].selected);
    }

    #[test]
    fn bracketed_paste_mode_is_visible_to_the_ui() {
        let (mut term, _rx) = terminal(10, 2);
        assert!(!term.bracketed_paste());
        term.feed(b"\x1b[?2004h");
        assert!(term.bracketed_paste());
    }

    #[test]
    fn double_click_selects_a_word_and_triple_click_selects_a_line() {
        let (mut term, _rx) = terminal(22, 2);
        term.feed(b"foo bar baz\r\nsecond line");
        term.select_word(0, 5);
        assert_eq!(term.selection_text().as_deref(), Some("bar"));
        term.select_line(0, 1);
        assert_eq!(term.selection_text().as_deref(), Some("foo bar baz\n"));
        term.select_word(1, 0);
        assert_eq!(term.selection_text().as_deref(), Some("second"));
        term.clear_selection();
    }

    #[test]
    fn the_terminal_answers_a_cursor_position_query_through_the_channel() {
        let (mut term, rx) = terminal(10, 4);
        term.feed(b"\x1b[6n");
        let answer = rx.try_recv().expect("a reply on the channel");
        assert_eq!(String::from_utf8_lossy(&answer), "\x1b[1;1R");
    }
}
