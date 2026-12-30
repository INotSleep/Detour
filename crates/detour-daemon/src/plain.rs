//! What a terminal shows, as plain text: the output of a session followed the way a terminal
//! follows it (the line editing of a shell, progress on one line, `clear`), without its colors
//! and control codes. Full-screen programs (`vim`, `less`: the alternate screen) are left out.

use std::collections::VecDeque;

use unicode_width::UnicodeWidthChar;
use vte::{Params, Parser, Perform};

/// The largest terminal followed, and how many marks may sit on one character: a server decides
/// what is written, not how much memory it takes.
const MAX_SIZE: usize = 1000;
const MAX_MARKS: usize = 8;

#[derive(Clone)]
struct Cell {
    /// `\0` is the second half of a wide character.
    c: char,
    marks: String,
}

const BLANK: Cell = Cell { c: ' ', marks: String::new() };

#[derive(Clone, Default)]
struct Row {
    cells: Vec<Cell>,
    /// The line goes on in the next row: it didn't fit the terminal's width.
    wrapped: bool,
    /// Was there before the recording began.
    before: bool,
}

impl Row {
    fn is_empty(&self) -> bool {
        self.cells.iter().all(|c| c.c == ' ' && c.marks.is_empty())
    }

    fn write_to(&self, out: &mut String) {
        let end = if self.wrapped { self.cells.len() } else { self.cells.iter().rposition(|c| c.c != ' ' || !c.marks.is_empty()).map_or(0, |i| i + 1) };
        for cell in self.cells[..end].iter().filter(|c| c.c != '\0') {
            out.push(cell.c);
            out.push_str(&cell.marks);
        }
    }
}

/// Follows a session's output; `take` gives the text that no longer changes, `screen` what still may.
pub struct Plain {
    parser: Parser,
    term: Term,
}

struct Term {
    cols: usize,
    rows: VecDeque<Row>,
    row: usize,
    col: usize,
    /// The last column is written: the next character goes to the next row.
    full: bool,
    /// The rows that scroll, first and last.
    region: (usize, usize),
    saved: (usize, usize),
    /// A full-screen program has the terminal: where the cursor was before it.
    alt: Option<(usize, usize)>,
    insert: bool,
    no_wrap: bool,
    concealed: bool,
    /// Line drawing characters instead of letters: in G0 and G1, and which of them is in use.
    drawing: [bool; 2],
    set: usize,
    last: char,
    done: String,
}

impl Plain {
    pub fn new(cols: u32, rows: u32) -> Self {
        let (cols, rows) = clamp(cols, rows);
        Plain {
            parser: Parser::new(),
            term: Term {
                cols,
                rows: vec![Row::default(); rows].into(),
                row: 0,
                col: 0,
                full: false,
                region: (0, rows - 1),
                saved: (0, 0),
                alt: None,
                insert: false,
                no_wrap: false,
                concealed: false,
                drawing: [false; 2],
                set: 0,
                last: ' ',
                done: String::new(),
            },
        }
    }

    pub fn write(&mut self, bytes: &[u8]) {
        self.parser.advance(&mut self.term, bytes);
    }

    pub fn resize(&mut self, cols: u32, rows: u32) {
        let (cols, rows) = clamp(cols, rows);
        let t = &mut self.term;
        t.cols = cols;
        while t.rows.len() > rows {
            // The rows under the cursor go first when they are empty, as in a terminal.
            if t.rows.len() - 1 > t.row && t.rows.back().is_some_and(Row::is_empty) {
                t.rows.pop_back();
            } else {
                t.commit_first();
                t.row = t.row.saturating_sub(1);
                t.saved.0 = t.saved.0.saturating_sub(1);
                if let Some(at) = &mut t.alt {
                    at.0 = at.0.saturating_sub(1);
                }
            }
        }
        t.rows.resize(rows, Row::default());
        t.region = (0, rows - 1);
        t.go(t.row, t.col);
    }

    /// What came so far is not wanted, apart from the line the cursor is on (a shell's prompt).
    pub fn start_here(&mut self) {
        let t = &mut self.term;
        t.done.clear();
        let cursor = t.alt.map_or(t.row, |at| at.0);
        let mut line = cursor;
        while line > 0 && t.rows[line - 1].wrapped {
            line -= 1;
        }
        for (i, row) in t.rows.iter_mut().enumerate() {
            row.before = i < line || (i > cursor && !row.is_empty());
        }
    }

    /// The text that no longer changes since the last call.
    pub fn take(&mut self) -> String {
        std::mem::take(&mut self.term.done)
    }

    /// What is on the screen, below the text already taken.
    pub fn screen(&self) -> String {
        let mut out = String::new();
        let rows: Vec<&Row> = self.term.rows.iter().filter(|r| !r.before).collect();
        let Some(end) = rows.iter().rposition(|r| !r.is_empty()) else { return out };
        for row in &rows[..=end] {
            row.write_to(&mut out);
            if !row.wrapped {
                out.push('\n');
            }
        }
        out
    }
}

fn clamp(cols: u32, rows: u32) -> (usize, usize) {
    ((cols as usize).clamp(2, MAX_SIZE), (rows as usize).clamp(1, MAX_SIZE))
}

impl Term {
    fn go(&mut self, row: usize, col: usize) {
        self.row = row.min(self.rows.len() - 1);
        self.col = col.min(self.cols - 1);
        self.full = false;
    }

    /// The first row leaves the screen for good.
    fn commit_first(&mut self) {
        if let Some(row) = self.rows.pop_front()
            && !row.before
        {
            row.write_to(&mut self.done);
            if !row.wrapped {
                self.done.push('\n');
            }
        }
    }

    /// The screen is wiped: its text is kept as if it had scrolled away.
    fn commit_screen(&mut self) {
        let n = self.rows.len();
        let used = self.rows.iter().rposition(|r| !r.is_empty()).map_or(0, |i| i + 1);
        if let Some(last) = used.checked_sub(1) {
            self.rows[last].wrapped = false;
        }
        for _ in 0..used {
            self.commit_first();
        }
        self.rows.clear();
        self.rows.resize(n, Row::default());
    }

    fn scroll_up(&mut self) {
        let (top, bottom) = self.region;
        if top == 0 {
            self.commit_first();
            self.rows.insert(bottom, Row::default());
        } else {
            self.rows.remove(top);
            self.rows.insert(bottom, Row::default());
        }
    }

    fn scroll_down(&mut self) {
        let (top, bottom) = self.region;
        self.rows.remove(bottom);
        self.rows.insert(top, Row::default());
    }

    fn line_feed(&mut self) {
        if self.row == self.region.1 {
            self.scroll_up();
        } else if self.row + 1 < self.rows.len() {
            self.row += 1;
        }
        self.full = false;
    }

    /// Blanks a row's columns from `from` up to `to`.
    fn erase(&mut self, row: usize, from: usize, to: usize) {
        let row = &mut self.rows[row];
        if to >= row.cells.len() {
            row.cells.truncate(from);
            row.wrapped = false;
        } else if from < to {
            row.cells[from..to].fill(BLANK);
        }
    }

    fn put(&mut self, c: char, width: usize) {
        if self.full && !self.no_wrap || self.col + width > self.cols {
            self.rows[self.row].wrapped = !self.no_wrap;
            if self.no_wrap {
                self.col = self.cols - width;
            } else {
                // A row that wide characters don't fill ends where they stop.
                self.line_feed();
                self.col = 0;
            }
        }
        self.full = false;
        let (col, cols) = (self.col, self.cols);
        let row = &mut self.rows[self.row];
        row.before = false;
        if row.cells.len() < col + width {
            row.cells.resize(col + width, BLANK);
        }
        if self.insert {
            for _ in 0..width {
                row.cells.insert(col, BLANK);
            }
            row.cells.truncate(cols);
        }
        // Half of a wide character written over takes the other half with it.
        if row.cells[col].c == '\0' && col > 0 {
            row.cells[col - 1] = BLANK;
        }
        if row.cells.get(col + width).is_some_and(|x| x.c == '\0') {
            row.cells[col + width] = BLANK;
        }
        row.cells[col] = Cell { c, marks: String::new() };
        if width == 2 {
            row.cells[col + 1] = Cell { c: '\0', marks: String::new() };
        }
        self.col += width;
        if self.col >= cols {
            self.col = cols - 1;
            self.full = true;
        }
    }

    fn set_alt(&mut self, on: bool) {
        match (on, self.alt) {
            (true, None) => self.alt = Some((self.row, self.col)),
            (false, Some((row, col))) => {
                self.alt = None;
                self.go(row, col);
            }
            _ => {}
        }
    }
}

/// The DEC line drawing character a letter stands for.
fn drawn(c: char) -> char {
    const FROM: &str = "`afgjklmnopqrstuvwxyz{|}~";
    const TO: &str = "◆▒°±┘┐┌└┼⎺⎻─⎼⎽├┤┴┬│≤≥π≠£·";
    FROM.chars().zip(TO.chars()).find(|(f, _)| *f == c).map_or(c, |(_, t)| t)
}

impl Perform for Term {
    fn print(&mut self, c: char) {
        if self.alt.is_some() || c.is_control() {
            return;
        }
        let c = if self.drawing[self.set] { drawn(c) } else { c };
        match c.width().unwrap_or(0) {
            0 => {
                let at = if self.full { self.col } else { self.col.wrapping_sub(1) };
                if let Some(row) = self.rows.get_mut(self.row) {
                    let at = if row.cells.get(at).is_some_and(|x| x.c == '\0') { at.wrapping_sub(1) } else { at };
                    if let Some(cell) = row.cells.get_mut(at)
                        && cell.marks.chars().count() < MAX_MARKS
                        && !self.concealed
                    {
                        cell.marks.push(c);
                    }
                }
            }
            width => {
                self.last = c;
                if self.concealed {
                    // Hidden from the person: written as the blank they saw.
                    for _ in 0..width {
                        self.put(' ', 1);
                    }
                } else {
                    self.put(c, width);
                }
            }
        }
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            0x0e => self.set = 1,
            0x0f => self.set = 0,
            _ if self.alt.is_some() => {}
            b'\n' | 0x0b | 0x0c => self.line_feed(),
            b'\r' => self.go(self.row, 0),
            0x08 => self.go(self.row, self.col.saturating_sub(1)),
            b'\t' => self.go(self.row, (self.col / 8 + 1) * 8),
            _ => {}
        }
    }

    fn csi_dispatch(&mut self, params: &Params, intermediates: &[u8], ignore: bool, action: char) {
        if ignore {
            return;
        }
        let all: Vec<u16> = params.iter().map(|p| p.first().copied().unwrap_or(0)).collect();
        if intermediates == b"?" {
            if let ('h' | 'l', on) = (action, action == 'h') {
                for p in all {
                    match p {
                        47 | 1047 | 1049 => self.set_alt(on),
                        7 => self.no_wrap = !on,
                        _ => {}
                    }
                }
            }
            return;
        }
        if !intermediates.is_empty() {
            return;
        }
        // Colors outlive a full-screen program, so what hides text is followed in it too.
        if action == 'm' {
            for p in if all.is_empty() { vec![0] } else { all } {
                match p {
                    0 | 28 => self.concealed = false,
                    8 => self.concealed = true,
                    // What follows is a color, not attributes.
                    38 | 48 | 58 => break,
                    _ => {}
                }
            }
            return;
        }
        if self.alt.is_some() {
            return;
        }
        let first = all.first().copied().unwrap_or(0) as usize;
        let n = first.max(1);
        let (row, col, last) = (self.row, self.col, self.rows.len() - 1);
        match action {
            'A' => self.go(row.saturating_sub(n), col),
            'B' | 'e' => self.go(row + n, col),
            'C' | 'a' => self.go(row, col + n),
            'D' => self.go(row, col.saturating_sub(n)),
            'E' => self.go(row + n, 0),
            'F' => self.go(row.saturating_sub(n), 0),
            'G' | '`' => self.go(row, n - 1),
            'd' => self.go(n - 1, col),
            'H' | 'f' => self.go(n - 1, (all.get(1).copied().unwrap_or(0) as usize).max(1) - 1),
            'J' => match first {
                0 if (row, col) == (0, 0) => self.commit_screen(),
                0 => {
                    self.erase(row, col, usize::MAX);
                    for r in row + 1..=last {
                        self.rows[r] = Row::default();
                    }
                }
                1 => {
                    self.erase(row, 0, col + 1);
                    for r in 0..row {
                        self.rows[r] = Row::default();
                    }
                }
                2 => self.commit_screen(),
                _ => {}
            },
            'K' => match first {
                0 => self.erase(row, col, usize::MAX),
                1 => self.erase(row, 0, col + 1),
                2 => self.erase(row, 0, usize::MAX),
                _ => {}
            },
            'X' => self.erase(row, col, col + n),
            'P' => {
                let cells = &mut self.rows[row].cells;
                if col < cells.len() {
                    cells.drain(col..(col + n).min(cells.len()));
                }
            }
            '@' => {
                let cols = self.cols;
                let cells = &mut self.rows[row].cells;
                if col < cells.len() {
                    cells.splice(col..col, std::iter::repeat_n(BLANK, n.min(cols - col)));
                    cells.truncate(cols);
                }
            }
            'L' | 'M' if (self.region.0..=self.region.1).contains(&row) => {
                for _ in 0..n.min(self.region.1 - row + 1) {
                    if action == 'L' {
                        self.rows.remove(self.region.1);
                        self.rows.insert(row, Row::default());
                    } else {
                        self.rows.remove(row);
                        self.rows.insert(self.region.1, Row::default());
                    }
                }
            }
            'S' => (0..n.min(last + 1)).for_each(|_| self.scroll_up()),
            'T' if all.len() <= 1 => (0..n.min(last + 1)).for_each(|_| self.scroll_down()),
            'b' => (0..n.min(self.cols)).for_each(|_| self.print(self.last)),
            'h' | 'l' if all.contains(&4) => self.insert = action == 'h',
            'r' => {
                let bottom = all.get(1).map_or(0, |&b| b as usize);
                let bottom = if bottom == 0 { last } else { (bottom - 1).min(last) };
                if n - 1 < bottom {
                    self.region = (n - 1, bottom);
                    self.go(0, 0);
                }
            }
            's' => self.saved = (row, col),
            'u' => self.go(self.saved.0, self.saved.1),
            _ => {}
        }
    }

    fn esc_dispatch(&mut self, intermediates: &[u8], _ignore: bool, byte: u8) {
        match (intermediates, byte) {
            (b"(", _) => self.drawing[0] = byte == b'0',
            (b")", _) => self.drawing[1] = byte == b'0',
            (b"", b'c') => {
                self.alt = None;
                self.commit_screen();
                self.region = (0, self.rows.len() - 1);
                (self.insert, self.no_wrap, self.concealed, self.drawing, self.set) = (false, false, false, [false; 2], 0);
                self.go(0, 0);
            }
            _ if self.alt.is_some() => {}
            (b"", b'7') => self.saved = (self.row, self.col),
            (b"", b'8') => self.go(self.saved.0, self.saved.1),
            (b"", b'D') => self.line_feed(),
            (b"", b'E') => {
                self.line_feed();
                self.col = 0;
            }
            (b"", b'M') if self.row == self.region.0 => self.scroll_down(),
            (b"", b'M') => self.go(self.row.saturating_sub(1), self.col),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on(cols: u32, rows: u32, output: &str) -> String {
        let mut p = Plain::new(cols, rows);
        p.write(output.as_bytes());
        p.take() + &p.screen()
    }
    fn text(output: &str) -> String {
        on(80, 24, output)
    }

    #[test]
    fn colors_titles_and_links_are_left_out() {
        assert_eq!(text("\x1b]0;me@web\x07\x1b[1;32mme@web\x1b[0m:\x1b[34m~\x1b[m$ ls\r\n\x1b]8;;https://x.y\x1b\\a.txt\x1b]8;;\x1b\\\r\n"), "me@web:~$ ls\na.txt\n");
    }

    #[test]
    fn what_was_typed_and_taken_back_is_not_there() {
        assert_eq!(text("$ sl\x08\x1b[K\x08\x1b[Kls\r\n"), "$ ls\n");
        // Inserted in the middle of a line, and a character deleted there.
        assert_eq!(text("$ cat fle\x08\x08\x1b[1@i\r\n$ abXc\x08\x08\x1b[1P\r\n"), "$ cat file\n$ abc\n");
    }

    #[test]
    fn progress_on_one_line_ends_as_it_ended() {
        assert_eq!(text("10%\r50%\r100%\r\ndone\r\n"), "100%\ndone\n");
        // Two lines redrawn by going back up, as docker does.
        assert_eq!(text("a: 1%\r\nb: 1%\r\n\x1b[2A\x1b[2Ka: 100%\r\n\x1b[2Kb: 100%\r\n"), "a: 100%\nb: 100%\n");
    }

    #[test]
    fn a_line_wider_than_the_terminal_stays_one_line() {
        assert_eq!(on(10, 3, "0123456789abcdefghij!\r\nnext\r\n"), "0123456789abcdefghij!\nnext\n");
        // Exactly as wide as the terminal: the line break after it is its own.
        assert_eq!(on(10, 3, "0123456789\r\nnext\r\n"), "0123456789\nnext\n");
        // A shell editing a wrapped command goes back up into it.
        assert_eq!(on(10, 4, "$ 01234567 \r890\x1b[A\r\x1b[2CX\r\n\r\n"), "$ X1234567890\n");
    }

    #[test]
    fn text_scrolled_or_cleared_away_is_kept() {
        let long: String = (1..=100).map(|i| format!("line {i}\r\n")).collect();
        assert_eq!(on(80, 5, &long), long.replace('\r', ""));
        assert_eq!(text("before\r\n$ clear\r\n\x1b[H\x1b[2J\x1b[3J$ after\r\n"), "before\n$ clear\n$ after\n");
        assert_eq!(text("before\r\n\x1b[H\x1b[J$ after\r\n"), "before\n$ after\n");
    }

    #[test]
    fn a_full_screen_program_leaves_nothing() {
        assert_eq!(text("$ vim a\r\n\x1b[?1049h\x1b[2J\x1b[Hsecret file\r\n~\r\n\x1b[?1049l$ ls\r\n"), "$ vim a\n$ ls\n");
    }

    #[test]
    fn wide_characters_marks_and_line_drawing() {
        assert_eq!(on(5, 3, "日本語x\r\n"), "日本語x\n");
        assert_eq!(text("e\u{301}te\u{301}\r\n"), "e\u{301}te\u{301}\n");
        assert_eq!(text("\x1b(0lqk\x1b(B ok\r\n"), "┌─┐ ok\n");
        assert_eq!(text("日\x08\x08ab\r\n"), "ab\n");
    }

    #[test]
    fn hidden_text_is_blank() {
        assert_eq!(text("a\x1b[8mhidden\x1b[0mb\r\n"), "a      b\n");
        // A color's number is not an attribute.
        assert_eq!(text("\x1b[38;5;8mgrey\x1b[0m\r\n"), "grey\n");
    }

    #[test]
    fn recording_starts_with_the_line_the_cursor_is_on() {
        let mut p = Plain::new(80, 24);
        p.write(b"old\r\noutput\r\n$ ");
        p.start_here();
        assert_eq!((p.take(), p.screen()), (String::new(), "$\n".into()));
        p.write(b"new\r\nout\r\n");
        assert_eq!(p.screen(), "$ new\nout\n");
        p.write(b"\x1b[H\x1b[2J$ ");
        assert_eq!((p.take(), p.screen()), ("$ new\nout\n".into(), "$\n".into()));
        // From inside a full-screen program: what comes after it.
        let mut p = Plain::new(80, 24);
        p.write(b"old\r\n$ vim\r\n\x1b[?1049hfile");
        p.start_here();
        p.write(b"more\x1b[?1049l$ x\r\n");
        assert_eq!(p.screen(), "$ x\n");
    }

    #[test]
    fn resizing_keeps_the_text() {
        let mut p = Plain::new(20, 10);
        p.write(b"one\r\ntwo\r\nthree\r\nfour\r\n$ ");
        p.resize(10, 3);
        p.write(b"ls\r\nfive\r\n");
        p.resize(40, 20);
        p.write(b"six\r\n");
        assert_eq!(p.take() + &p.screen(), "one\ntwo\nthree\nfour\n$ ls\nfive\nsix\n");
    }

    /// Whatever a server sends, in any pieces: no panic, and no control characters in the text.
    #[test]
    fn any_bytes_are_safe() {
        let mut seed = 7u64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let pieces: Vec<Vec<u8>> = ["\x1b[", "\x1b", "?1049h", "?1049l", "\r", "\n", "\t", "\x08", "日", "\u{301}", "abc", ";", "9", "999", "0"].iter().map(|s| s.as_bytes().to_vec()).chain((b'@'..=b'~').map(|b| vec![0x1b, b'[', b'3', b])).collect();
        for _ in 0..300 {
            let mut p = Plain::new(next() as u32 % 30, next() as u32 % 8);
            for _ in 0..400 {
                match next() % 40 {
                    0 => p.resize(next() as u32 % 30, next() as u32 % 8),
                    1 => p.start_here(),
                    2 => p.write(&next().to_le_bytes()),
                    _ => p.write(&pieces[next() as usize % pieces.len()]),
                }
                let t = p.take() + &p.screen();
                assert!(t.chars().all(|c| c == '\n' || !c.is_control()), "{t:?}");
            }
        }
    }
}
