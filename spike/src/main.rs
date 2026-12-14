//! Feasibility probe: can `alacritty_terminal` carry a kubectl session's byte stream
//! far enough that our own renderer only has to read a cell grid?
//!
//! It feeds a canned stream that resembles real `kubectl` output (SGR colours, a
//! table with a wide (CJK) column, a line that wraps, and enough lines to push the
//! first ones into scrollback), then prints:
//!
//!   1. the visible grid as text (what the user would read),
//!   2. every cell that carries a non-default attribute (what the renderer must paint),
//!   3. scrollback accounting (what a "scroll up" has to own).
//!
//! Everything here runs on any OS; the Windows-only half lives in `winpty.rs`.

use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::{Config, Term};
use alacritty_terminal::vte::ansi::Processor;

/// The terminal size the probe renders at. 80x24 is the size a kubectl table is
/// usually tuned for.
const COLS: usize = 80;
const ROWS: usize = 24;
const HISTORY: usize = 200;

struct Size;

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        ROWS
    }
    fn screen_lines(&self) -> usize {
        ROWS
    }
    fn columns(&self) -> usize {
        COLS
    }
    fn history_size(&self) -> usize {
        HISTORY
    }
}

/// Collects the events a terminal must react to outside the grid.
#[derive(Default)]
struct Recorder;

impl EventListener for Recorder {
    fn send_event(&self, event: Event) {
        // `send_event` takes `&self`, so a real client mirrors these into a channel;
        // here a debug print is enough to prove they fire at all.
        match event {
            Event::Title(title) => eprintln!("event: title = {title}"),
            Event::Bell => eprintln!("event: bell"),
            Event::PtyWrite(text) => eprintln!("event: pty write = {text:?}"),
            other => eprintln!("event: {other:?}"),
        }
    }
}

fn feed(term: &mut Term<Recorder>, parser: &mut Processor, bytes: &[u8]) {
    parser.advance(term, bytes);
}

/// Renders the visible grid as text, trimming trailing blanks per line. A wide
/// (CJK) character is written once: its second cell is a spacer that the renderer
/// skips rather than paints.
fn dump(term: &Term<Recorder>) -> String {
    // The renderer must read through `display_iter`: it is the iteration that
    // accounts for `display_offset` (scrolling), so a scrolled viewport renders
    // the history lines rather than the tail. Indexing `grid[Line(i)]` directly
    // ignores the offset and silently paints the tail at every scroll position
    // -- the first trap this probe hit.
    //
    // The second trap: a row is laid out in *columns*, not characters. A wide
    // (CJK) character owns two columns, so padding computed from `chars().count()`
    // drifts by one column per CJK character painted.
    let grid = term.grid();
    let mut rows: Vec<(i32, String, usize)> = Vec::new();
    for indexed in grid.display_iter() {
        let line = indexed.point.line.0;
        if rows.last().map(|(l, _, _)| *l) != Some(line) {
            rows.push((line, String::new(), 0));
        }
        let cell = indexed.cell;
        if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
            continue;
        }
        let row = rows.last_mut().expect("row pushed above");
        let pad = indexed.point.column.0.saturating_sub(row.2);
        row.1.extend(std::iter::repeat_n(' ', pad));
        row.2 = indexed.point.column.0
            + if cell.flags.contains(Flags::WIDE_CHAR) {
                2
            } else {
                1
            };
        row.1.push(cell.c);
    }
    let mut out = String::new();
    for (_, row, _) in rows {
        out.push_str(row.trim_end());
        out.push('\n');
    }
    out
}

/// Every cell whose appearance differs from the default cell: the exact set a
/// renderer has to paint, and the proof that colour reaches us as data.
fn attributed_cells(term: &Term<Recorder>) -> Vec<(usize, usize, char, String)> {
    let grid = term.grid();
    let mut out = Vec::new();
    for line in 0..ROWS {
        for column in 0..COLS {
            let cell = &grid[Line(line as i32)][Column(column)];
            let default = Cell::default();
            if cell.fg != default.fg || cell.bg != default.bg || !cell.flags.is_empty() {
                out.push((
                    line,
                    column,
                    cell.c,
                    format!("fg={:?} bg={:?} flags={:?}", cell.fg, cell.bg, cell.flags),
                ));
            }
        }
    }
    out
}

/// The stream a real session would produce: coloured headings, a table whose
/// values contain Chinese, a long line that wraps, and a scrolled-away banner.
fn session_stream() -> Vec<u8> {
    let mut s = String::new();
    // A banner that must end up in scrollback.
    s.push_str("\x1b[1;36m== kubeterm probe ==\x1b[0m\r\n");
    s.push_str("\x1b[2m连接 生产-A\x1b[0m\r\n\r\n");
    // A kubectl-style table: bold header, then rows, one value with CJK.
    s.push_str("\x1b[1mNAME                          READY   STATUS    AGE\x1b[0m\r\n");
    s.push_str("web-7d9c8f5b6-4xk2p          1/1     \x1b[32mRunning\x1b[0m   3d\r\n");
    s.push_str("web-7d9c8f5b6-q8mzn          0/1     \x1b[33mPending\x1b[0m   12m\r\n");
    s.push_str("job-zh-5f8b9                 1/1     \x1b[32mRunning\x1b[0m   2h\r\n");
    // A CJK value: the renderer must see one wide cell plus a spacer.
    s.push_str("中文名称-测试-01             1/1     \x1b[32mRunning\x1b[0m   9m\r\n");
    // Enough lines to push the banner out of the viewport.
    for i in 0..30 {
        s.push_str(&format!(
            "filler-{i:02}                  1/1     Running   1m\r\n"
        ));
    }
    // A wrapping line, then a cursor-addressed overwrite of row 3 column 1.
    s.push_str("a line long enough to wrap past the eighty column edge of this terminal, twice over, ok\r\n");
    s.push_str("\x1b[4;1H\x1b[31moverwritten\x1b[0m");
    s.into_bytes()
}

fn main() {
    let mut term = Term::new(Config::default(), &Size, Recorder::default());
    let mut parser = Processor::new();
    feed(&mut term, &mut parser, &session_stream());

    println!("--- visible grid (80x24) ---");
    print!("{}", dump(&term));

    println!("\n--- scrollback: 15 lines up, then back to the tail ---");
    term.scroll_display(Scroll::Delta(15));
    let scrolled = dump(&term);
    let head: Vec<&str> = scrolled.lines().take(6).collect();
    println!("display_offset = {}", term.grid().display_offset());
    for line in &head {
        println!("  | {line}");
    }
    term.scroll_display(Scroll::Delta(-15));
    println!("display_offset = {} (tail)", term.grid().display_offset());

    println!("\n--- attributed cells (first 12) ---");
    for (line, column, c, attrs) in attributed_cells(&term).into_iter().take(12) {
        println!("line {line:02} col {column:02} {c:?} {attrs}");
    }

    println!("\n--- scrollback ---");
    println!(
        "history_size = {}, display_offset = {}, total_lines = {}",
        HISTORY,
        term.grid().display_offset(),
        term.grid().total_lines()
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn probe(bytes: &[u8]) -> Term<Recorder> {
        let mut term = Term::new(Config::default(), &Size, Recorder::default());
        let mut parser = Processor::new();
        feed(&mut term, &mut parser, bytes);
        term
    }

    #[test]
    fn wide_char_occupies_two_columns() {
        let term = probe("中文".as_bytes());
        let grid = term.grid();
        let first = &grid[Line(0)][Column(0)];
        let spacer = &grid[Line(0)][Column(1)];
        let third = &grid[Line(0)][Column(2)];
        assert_eq!(first.c, '中');
        assert!(first.flags.contains(Flags::WIDE_CHAR));
        assert!(spacer.flags.contains(Flags::WIDE_CHAR_SPACER));
        assert_eq!(third.c, '文');
    }

    #[test]
    fn sgr_colours_survive_as_cell_data() {
        let term = probe(b"\x1b[31mred\x1b[0m plain");
        let grid = term.grid();
        let red = &grid[Line(0)][Column(0)];
        let plain = &grid[Line(0)][Column(4)];
        assert_ne!(red.fg, Cell::default().fg);
        assert_eq!(plain.fg, Cell::default().fg);
    }

    #[test]
    fn long_lines_wrap_inside_the_viewport() {
        let line = "x".repeat(COLS + 5);
        let term = probe(line.as_bytes());
        let grid = term.grid();
        assert_eq!(grid[Line(0)][Column(COLS - 1)].c, 'x');
        assert_eq!(grid[Line(1)][Column(4)].c, 'x');
        assert_eq!(grid[Line(1)][Column(5)].c, ' ');
    }

    #[test]
    fn output_past_the_viewport_enters_scrollback() {
        let mut bytes = Vec::new();
        for i in 0..(ROWS + 10) {
            bytes.extend_from_slice(format!("line {i}\r\n").as_bytes());
        }
        let term = probe(&bytes);
        assert!(
            term.grid().history_size() >= 10,
            "history should hold the scrolled lines"
        );
        assert!(
            term.grid().display_offset() == 0,
            "the viewport still follows the tail"
        );
    }

    #[test]
    fn cursor_addressing_overwrites_in_place() {
        let term = probe(b"aaaa\r\nbbbb\x1b[2;1HXX");
        let grid = term.grid();
        assert_eq!(grid[Line(1)][Column(0)].c, 'X');
        assert_eq!(grid[Line(1)][Column(2)].c, 'b');
    }
}
