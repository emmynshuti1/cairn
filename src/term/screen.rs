//! A small VT/ANSI screen emulator for the embedded terminal.
//!
//! It understands what ConPTY emits for ordinary shells: printable text,
//! CR/LF/BS/TAB, cursor movement, erase in line/display, insert/delete
//! characters and lines, scroll regions, the alternate screen, and 16-,
//! 256- and true-colour text with backgrounds. Lines that scroll off the top go to a scrollback buffer.

use std::collections::VecDeque;

/// Colours are -1 (default), 0–15 (the theme's ANSI palette) or
/// `RGB | 0xRRGGBB` for 256- and true-colour values.
pub const DEFAULT: i32 = -1;
pub const RGB: i32 = 0x100_0000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Style {
    pub fg: i32,
    pub bg: i32,
    pub bold: bool,
    pub dim: bool,
    pub underline: bool,
    pub inverse: bool,
}

impl Default for Style {
    fn default() -> Style {
        Style { fg: DEFAULT, bg: DEFAULT, bold: false, dim: false, underline: false, inverse: false }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cell {
    /// '\0' marks the second half of a double-width character.
    pub ch: char,
    pub style: Style,
    /// In the last column: the text goes on in the next line, which only
    /// began because this one was full.
    pub goes_on: bool,
}

impl Default for Cell {
    fn default() -> Cell {
        Cell { ch: ' ', style: Style::default(), goes_on: false }
    }
}

/// A run of same-styled text, for drawing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub text: String,
    /// First column and number of columns covered.
    pub col: usize,
    pub cells: usize,
    pub style: Style,
}

/// Characters that take two columns (CJK, emoji).
pub fn is_wide(c: char) -> bool {
    matches!(c as u32,
        0x1100..=0x115F | 0x231A..=0x231B | 0x23E9..=0x23EC | 0x2614..=0x2615 | 0x26A1 | 0x2705 | 0x274C | 0x2753..=0x2755 | 0x2757 | 0x2795..=0x2797
        | 0x2B50 | 0x2B55 | 0x2E80..=0x303E | 0x3041..=0x33FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xA000..=0xA4CF | 0xAC00..=0xD7A3
        | 0xF900..=0xFAFF | 0xFE30..=0xFE6F | 0xFF00..=0xFF60 | 0xFFE0..=0xFFE6 | 0x1F300..=0x1F64F | 0x1F680..=0x1F6FF | 0x1F900..=0x1F9FF | 0x1FA70..=0x1FAFF | 0x20000..=0x3FFFD)
}

/// Combining marks and joiners: no column of their own.
fn is_zero_width(c: char) -> bool {
    matches!(c as u32, 0x0300..=0x036F | 0x200B..=0x200F | 0x2060 | 0xFE00..=0xFE0F | 0xFEFF)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Ground,
    Esc,
    Csi,
    Osc,
    OscEsc,
    Charset,
}

pub struct Screen {
    pub cols: usize,
    pub rows: usize,
    grid: Vec<Vec<Cell>>,
    saved_main: Option<Vec<Vec<Cell>>>,
    pub scrollback: VecDeque<Vec<Cell>>,
    pub max_scrollback: usize,
    pub cx: usize,
    pub cy: usize,
    saved_cursor: (usize, usize),
    pub cursor_visible: bool,
    top: usize,
    bottom: usize,
    style: Style,
    state: State,
    params: String,
    utf8: Vec<u8>,
    wrap_pending: bool,
    pub title: String,
    osc: Vec<u8>,
    /// Arrow keys send application sequences (vim, less, htop…).
    pub app_cursor: bool,
    /// Pasted text should be wrapped in bracketed-paste markers.
    pub bracketed_paste: bool,
    /// What the program wants to know about the mouse: 0 nothing, 1 clicks,
    /// 2 also dragging, 3 every movement.
    pub mouse: u8,
    /// Positions as numbers ("SGR"); the older way ends at column 223.
    mouse_sgr: bool,
    /// Answers to questions the program asked the terminal; send them back.
    pub replies: Vec<u8>,
    /// Bumped on every change, so the UI knows when to redraw.
    pub generation: u64,
}

impl Screen {
    pub fn new(cols: usize, rows: usize) -> Screen {
        let cols = cols.max(10);
        let rows = rows.max(3);
        Screen {
            cols,
            rows,
            grid: vec![vec![Cell::default(); cols]; rows],
            saved_main: None,
            scrollback: VecDeque::new(),
            max_scrollback: 5000,
            cx: 0,
            cy: 0,
            saved_cursor: (0, 0),
            cursor_visible: true,
            top: 0,
            bottom: rows - 1,
            style: Style::default(),
            state: State::Ground,
            params: String::new(),
            utf8: Vec::new(),
            wrap_pending: false,
            title: String::new(),
            osc: Vec::new(),
            app_cursor: false,
            bracketed_paste: false,
            mouse: 0,
            mouse_sgr: false,
            replies: Vec::new(),
            generation: 0,
        }
    }

    /// Shows the second screen that full-screen programs use.
    pub fn full_screen(&self) -> bool {
        self.saved_main.is_some()
    }

    /// What to send for a mouse event, if the program asked for it.
    /// `button`: 0 left, 1 middle, 2 right, 3 none, 64 wheel up, 65 wheel
    /// down; `held`: shift 4, alt 8, control 16.
    pub fn mouse_event(&self, button: u8, down: bool, moved: bool, col: usize, row: usize, held: u8) -> Option<Vec<u8>> {
        let wanted = match (moved, button) {
            _ if self.mouse == 0 => false,
            (false, _) => true,
            (true, 3) => self.mouse == 3,
            (true, _) => self.mouse >= 2,
        };
        if !wanted || col >= self.cols || row >= self.rows {
            return None;
        }
        let code = button + held + if moved { 32 } else { 0 };
        if self.mouse_sgr {
            return Some(format!("\x1b[<{code};{};{}{}", col + 1, row + 1, if down || moved { 'M' } else { 'm' }).into_bytes());
        }
        // The older form can't say which button was let go.
        let code = if down || moved { code } else { 3 + held };
        (col < 223 && row < 223).then(|| vec![0x1B, b'[', b'M', 32 + code, 33 + col as u8, 33 + row as u8])
    }

    pub fn resize(&mut self, cols: usize, rows: usize) {
        let cols = cols.max(10);
        let rows = rows.max(3);
        if cols == self.cols && rows == self.rows {
            return;
        }
        for line in &mut self.grid {
            line.resize(cols, Cell::default());
        }
        // Shrinking: drop rows below the cursor first, then move rows from
        // the top into scrollback.
        while self.grid.len() > rows {
            if self.grid.len() - 1 > self.cy {
                self.grid.pop();
            } else {
                let l = self.grid.remove(0);
                self.push_scrollback(l);
                self.cy = self.cy.saturating_sub(1);
            }
        }
        while self.grid.len() < rows {
            self.grid.push(vec![Cell::default(); cols]);
        }
        self.cols = cols;
        self.rows = rows;
        self.top = 0;
        self.bottom = rows - 1;
        self.cx = self.cx.min(cols - 1);
        self.cy = self.cy.min(rows - 1);
        self.generation += 1;
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.byte(b);
        }
        self.generation += 1;
    }

    fn byte(&mut self, b: u8) {
        match self.state {
            State::Ground => {
                if !self.utf8.is_empty() || b >= 0x80 {
                    self.utf8.push(b);
                    match std::str::from_utf8(&self.utf8) {
                        Ok(s) => {
                            let c = s.chars().next().unwrap_or('?');
                            self.utf8.clear();
                            self.print(c);
                        }
                        Err(e) if e.error_len().is_some() || self.utf8.len() >= 4 => {
                            self.utf8.clear();
                            self.print('\u{FFFD}');
                        }
                        Err(_) => {}
                    }
                    return;
                }
                match b {
                    0x1B => self.state = State::Esc,
                    b'\r' => {
                        self.cx = 0;
                        self.wrap_pending = false;
                    }
                    b'\n' | 0x0B | 0x0C => self.linefeed(),
                    0x08 => {
                        self.cx = self.cx.saturating_sub(1);
                        self.wrap_pending = false;
                    }
                    b'\t' => {
                        self.cx = ((self.cx / 8 + 1) * 8).min(self.cols - 1);
                    }
                    0x07 | 0x00 => {}
                    c if c >= 0x20 => self.print(c as char),
                    _ => {}
                }
            }
            State::Esc => {
                self.state = State::Ground;
                match b {
                    b'[' => {
                        self.params.clear();
                        self.state = State::Csi;
                    }
                    b']' => {
                        self.osc.clear();
                        self.state = State::Osc;
                    }
                    b'(' | b')' | b'*' | b'+' => self.state = State::Charset,
                    b'7' => self.saved_cursor = (self.cx, self.cy),
                    b'8' => (self.cx, self.cy) = self.saved_cursor,
                    b'D' => self.linefeed(),
                    b'E' => {
                        self.cx = 0;
                        self.linefeed();
                    }
                    b'M' => self.reverse_index(),
                    b'c' => self.reset(),
                    _ => {}
                }
            }
            State::Charset => self.state = State::Ground,
            State::Osc => match b {
                0x07 => self.end_osc(),
                0x1B => self.state = State::OscEsc,
                _ => {
                    if self.osc.len() < 512 {
                        self.osc.push(b);
                    }
                }
            },
            State::OscEsc => self.end_osc(),
            State::Csi => {
                if (0x30..=0x3F).contains(&b) || (0x20..=0x2F).contains(&b) {
                    if self.params.len() < 64 {
                        self.params.push(b as char);
                    }
                } else {
                    self.state = State::Ground;
                    let params = std::mem::take(&mut self.params);
                    self.csi(b, &params);
                }
            }
        }
    }

    fn end_osc(&mut self) {
        self.state = State::Ground;
        let osc = String::from_utf8_lossy(&self.osc).into_owned();
        if let Some(t) = osc.strip_prefix("0;").or_else(|| osc.strip_prefix("2;")) {
            self.title = t.to_string();
        }
    }

    fn reset(&mut self) {
        let (c, r) = (self.cols, self.rows);
        let sb = std::mem::take(&mut self.scrollback);
        *self = Screen::new(c, r);
        self.scrollback = sb;
    }

    fn print(&mut self, c: char) {
        if is_zero_width(c) {
            return;
        }
        let wide = is_wide(c);
        if self.wrap_pending {
            if let Some(last) = self.grid.get_mut(self.cy).and_then(|l| l.last_mut()) {
                last.goes_on = true;
            }
            self.cx = 0;
            self.linefeed();
            self.wrap_pending = false;
        }
        if wide && self.cx + 1 >= self.cols {
            // No room for both halves on this line.
            self.cx = 0;
            self.linefeed();
        }
        let style = self.style;
        if let Some(line) = self.grid.get_mut(self.cy) {
            if let Some(cell) = line.get_mut(self.cx) {
                *cell = Cell { ch: c, style, goes_on: false };
            }
            if wide {
                if let Some(cell) = line.get_mut(self.cx + 1) {
                    *cell = Cell { ch: '\0', style, goes_on: false };
                }
                self.cx = (self.cx + 1).min(self.cols - 1);
            }
        }
        if self.cx + 1 >= self.cols {
            self.wrap_pending = true;
        } else {
            self.cx += 1;
        }
    }

    fn push_scrollback(&mut self, line: Vec<Cell>) {
        self.scrollback.push_back(line);
        while self.scrollback.len() > self.max_scrollback {
            self.scrollback.pop_front();
        }
    }

    fn linefeed(&mut self) {
        self.wrap_pending = false;
        if self.cy == self.bottom {
            self.scroll_up(1);
        } else if self.cy + 1 < self.rows {
            self.cy += 1;
        }
    }

    fn reverse_index(&mut self) {
        if self.cy == self.top {
            self.scroll_down(1);
        } else {
            self.cy = self.cy.saturating_sub(1);
        }
    }

    fn scroll_up(&mut self, n: usize) {
        for _ in 0..n {
            let line = self.grid.remove(self.top);
            // Only lines leaving the whole main screen are kept.
            if self.top == 0 && self.saved_main.is_none() {
                self.push_scrollback(line);
            }
            self.grid.insert(self.bottom, vec![Cell::default(); self.cols]);
        }
    }

    fn scroll_down(&mut self, n: usize) {
        for _ in 0..n {
            self.grid.remove(self.bottom);
            self.grid.insert(self.top, vec![Cell::default(); self.cols]);
        }
    }

    /// Erased cells take the current background colour, as in xterm.
    fn blank(&self) -> Cell {
        Cell { ch: ' ', style: Style { bg: self.style.bg, ..Style::default() }, goes_on: false }
    }

    fn clear_range(&mut self, y: usize, x0: usize, x1: usize) {
        let blank = self.blank();
        if let Some(line) = self.grid.get_mut(y) {
            for c in line.iter_mut().take(x1.min(self.cols)).skip(x0) {
                *c = blank;
            }
        }
    }

    fn csi(&mut self, cmd: u8, params: &str) {
        let private = params.starts_with('?');
        let nums: Vec<usize> = params.trim_start_matches(['?', '>', '=']).split(';').map(|p| p.parse().unwrap_or(0)).collect();
        let n = |i: usize| nums.get(i).copied().unwrap_or(0);
        let n1 = |i: usize| n(i).max(1);
        self.wrap_pending = false;
        match cmd {
            b'A' => self.cy = self.cy.saturating_sub(n1(0)).max(if self.cy >= self.top { self.top } else { 0 }),
            b'B' | b'e' => self.cy = (self.cy + n1(0)).min(if self.cy <= self.bottom { self.bottom } else { self.rows - 1 }),
            b'C' | b'a' => self.cx = (self.cx + n1(0)).min(self.cols - 1),
            b'D' => self.cx = self.cx.saturating_sub(n1(0)),
            b'E' => {
                self.cy = (self.cy + n1(0)).min(self.rows - 1);
                self.cx = 0;
            }
            b'F' => {
                self.cy = self.cy.saturating_sub(n1(0));
                self.cx = 0;
            }
            b'G' | b'`' => self.cx = (n1(0) - 1).min(self.cols - 1),
            b'd' => self.cy = (n1(0) - 1).min(self.rows - 1),
            b'H' | b'f' => {
                self.cy = (n1(0) - 1).min(self.rows - 1);
                self.cx = (n1(1) - 1).min(self.cols - 1);
            }
            b'J' => match n(0) {
                0 => {
                    self.clear_range(self.cy, self.cx, self.cols);
                    for y in self.cy + 1..self.rows {
                        self.clear_range(y, 0, self.cols);
                    }
                }
                1 => {
                    for y in 0..self.cy {
                        self.clear_range(y, 0, self.cols);
                    }
                    self.clear_range(self.cy, 0, self.cx + 1);
                }
                2 => {
                    for y in 0..self.rows {
                        self.clear_range(y, 0, self.cols);
                    }
                }
                3 => self.scrollback.clear(),
                _ => {}
            },
            b'K' => match n(0) {
                0 => self.clear_range(self.cy, self.cx, self.cols),
                1 => self.clear_range(self.cy, 0, self.cx + 1),
                _ => self.clear_range(self.cy, 0, self.cols),
            },
            b'X' => self.clear_range(self.cy, self.cx, self.cx + n1(0)),
            b'@' => {
                let (y, x, k) = (self.cy, self.cx, n1(0));
                let cols = self.cols;
                if let Some(line) = self.grid.get_mut(y) {
                    for _ in 0..k.min(cols - x) {
                        line.insert(x, Cell::default());
                        line.pop();
                    }
                }
            }
            b'P' => {
                let (y, x, k) = (self.cy, self.cx, n1(0));
                let cols = self.cols;
                if let Some(line) = self.grid.get_mut(y) {
                    for _ in 0..k.min(cols - x) {
                        line.remove(x);
                        line.push(Cell::default());
                    }
                }
            }
            b'L' if (self.top..=self.bottom).contains(&self.cy) => {
                for _ in 0..n1(0) {
                    self.grid.remove(self.bottom);
                    self.grid.insert(self.cy, vec![Cell::default(); self.cols]);
                }
            }
            b'M' if (self.top..=self.bottom).contains(&self.cy) => {
                for _ in 0..n1(0) {
                    self.grid.remove(self.cy);
                    self.grid.insert(self.bottom, vec![Cell::default(); self.cols]);
                }
            }
            b'S' => self.scroll_up(n1(0)),
            b'T' => self.scroll_down(n1(0)),
            b'r' => {
                let t = n1(0) - 1;
                let b = if n(1) == 0 { self.rows } else { n(1) }.min(self.rows) - 1;
                if t < b {
                    self.top = t;
                    self.bottom = b;
                    self.cx = 0;
                    self.cy = 0;
                }
            }
            b's' => self.saved_cursor = (self.cx, self.cy),
            b'u' => (self.cx, self.cy) = self.saved_cursor,
            b'm' if params.starts_with(['>', '?']) => {}
            b'm' => self.sgr(params),
            b'n' if !private && n(0) == 6 => {
                let r = format!("\x1b[{};{}R", self.cy + 1, self.cx + 1);
                self.replies.extend(r.bytes());
            }
            b'n' if !private && n(0) == 5 => self.replies.extend(b"\x1b[0n"),
            b'c' if !params.starts_with(['?', '>', '=']) => self.replies.extend(b"\x1b[?62;22c"),
            b'h' | b'l' if private => {
                let on = cmd == b'h';
                for &m in &nums {
                    match m {
                        1 => self.app_cursor = on,
                        25 => self.cursor_visible = on,
                        2004 => self.bracketed_paste = on,
                        1000 => self.mouse = on as u8,
                        1002 => self.mouse = if on { 2 } else { 0 },
                        1003 => self.mouse = if on { 3 } else { 0 },
                        1006 => self.mouse_sgr = on,
                        1049 | 1047 | 47 => self.alt_screen(on),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    fn alt_screen(&mut self, on: bool) {
        if on && self.saved_main.is_none() {
            let blank = vec![vec![Cell::default(); self.cols]; self.rows];
            self.saved_main = Some(std::mem::replace(&mut self.grid, blank));
            self.saved_cursor = (self.cx, self.cy);
        } else if !on {
            if let Some(mut main) = self.saved_main.take() {
                main.resize(self.rows, vec![Cell::default(); self.cols]);
                for l in &mut main {
                    l.resize(self.cols, Cell::default());
                }
                self.grid = main;
                (self.cx, self.cy) = self.saved_cursor;
            }
        }
    }

    fn sgr(&mut self, params: &str) {
        // Colours may be written 38;2;r;g;b or 38:2::r:g:b.
        let nums: Vec<usize> = params.replace("::", ":").split([';', ':']).map(|p| p.parse().unwrap_or(0)).collect();
        let colour = |i: usize| -> (i32, usize) {
            let at = |k: usize| nums.get(i + k).copied().unwrap_or(0);
            match nums.get(i + 1) {
                Some(5) => (indexed(at(2)), 2),
                Some(2) => (RGB | ((at(2).min(255) << 16 | at(3).min(255) << 8 | at(4).min(255)) as i32), 4),
                _ => (DEFAULT, 0),
            }
        };
        let mut i = 0;
        while i < nums.len() {
            let st = &mut self.style;
            match nums[i] {
                0 => *st = Style::default(),
                1 => st.bold = true,
                2 => st.dim = true,
                4 => st.underline = true,
                7 => st.inverse = true,
                22 => (st.bold, st.dim) = (false, false),
                24 => st.underline = false,
                27 => st.inverse = false,
                n @ 30..=37 => st.fg = n as i32 - 30,
                n @ 90..=97 => st.fg = n as i32 - 90 + 8,
                39 => st.fg = DEFAULT,
                n @ 40..=47 => st.bg = n as i32 - 40,
                n @ 100..=107 => st.bg = n as i32 - 100 + 8,
                49 => st.bg = DEFAULT,
                38 => {
                    let (c, skip) = colour(i);
                    st.fg = c;
                    i += skip;
                }
                48 => {
                    let (c, skip) = colour(i);
                    st.bg = c;
                    i += skip;
                }
                _ => {}
            }
            i += 1;
        }
    }

    /// Total lines: scrollback + screen.
    pub fn total_lines(&self) -> usize {
        self.scrollback.len() + self.rows
    }

    fn line(&self, i: usize) -> Option<&Vec<Cell>> {
        if i < self.scrollback.len() { self.scrollback.get(i) } else { self.grid.get(i - self.scrollback.len()) }
    }

    /// Line `i` of scrollback + screen, as styled spans (trailing blanks trimmed).
    pub fn line_spans(&self, i: usize) -> Vec<Span> {
        let Some(line) = self.line(i) else { return vec![] };
        let visible = |c: &Cell| c.ch != ' ' || c.style.bg != DEFAULT || c.style.inverse || c.style.underline;
        let end = line.iter().rposition(visible).map(|p| p + 1).unwrap_or(0);
        let mut spans: Vec<Span> = Vec::new();
        for (col, c) in line[..end].iter().enumerate() {
            match spans.last_mut() {
                // Double-width characters end a run so columns stay aligned
                // whatever font draws them.
                Some(s) if c.ch == '\0' => s.cells += 1,
                Some(s) if s.style == c.style && s.text.chars().count() == s.cells && !is_wide(c.ch) => {
                    s.text.push(c.ch);
                    s.cells += 1;
                }
                _ => spans.push(Span { text: c.ch.to_string(), col, cells: 1, style: c.style }),
            }
        }
        spans
    }

    /// Plain text of a line.
    pub fn line_text(&self, i: usize) -> String {
        self.line_range(i, 0, usize::MAX)
    }

    /// Plain text of columns `from..to` of a line, without trailing blanks.
    pub fn line_range(&self, i: usize, from: usize, to: usize) -> String {
        let Some(line) = self.line(i) else { return String::new() };
        let to = to.min(line.len());
        if from >= to {
            return String::new();
        }
        let s: String = line[from..to].iter().map(|c| c.ch).filter(|&c| c != '\0').collect();
        s.trim_end().to_string()
    }

    /// Text between two (line, column) positions, in either order.
    pub fn text_between(&self, a: (usize, usize), b: (usize, usize)) -> String {
        let (a, b) = if a <= b { (a, b) } else { (b, a) };
        let mut out = String::new();
        let last = b.0.min(self.total_lines().saturating_sub(1));
        for l in a.0..=last {
            let from = if l == a.0 { a.1 } else { 0 };
            let to = if l == b.0 { b.1 } else { usize::MAX };
            // What was only wrapped to fit stays one line, with its spaces.
            match self.line(l).filter(|c| l < last && c.last().is_some_and(|c| c.goes_on)) {
                Some(cells) => out.extend(cells[from.min(cells.len())..].iter().map(|c| c.ch).filter(|&c| c != '\0')),
                None => {
                    out.push_str(&self.line_range(l, from, to));
                    if l < last {
                        out.push_str("\r\n");
                    }
                }
            }
        }
        out
    }
}

/// xterm's 256-colour palette: 16 theme colours, a 6×6×6 cube, 24 greys.
fn indexed(n: usize) -> i32 {
    match n {
        0..=15 => n as i32,
        16..=231 => {
            let n = n - 16;
            let level = |v: usize| if v == 0 { 0 } else { 55 + v * 40 };
            RGB | (level(n / 36) << 16 | level(n / 6 % 6) << 8 | level(n % 6)) as i32
        }
        _ => {
            let g = 8 + (n.min(255) - 232) * 10;
            RGB | (g << 16 | g << 8 | g) as i32
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen_text(s: &Screen) -> Vec<String> {
        (s.scrollback.len()..s.total_lines()).map(|i| s.line_text(i)).collect()
    }

    #[test]
    fn prints_and_wraps() {
        let mut s = Screen::new(10, 3);
        s.feed(b"hello\r\nworld 12345678");
        assert_eq!(screen_text(&s), vec!["hello", "world 1234", "5678"]);
        // Copied, a wrapped line is one again.
        assert_eq!(s.text_between((0, 0), (2, 10)), "hello\r\nworld 12345678");
    }

    #[test]
    fn scrolls_into_scrollback() {
        let mut s = Screen::new(10, 3);
        s.feed(b"1\r\n2\r\n3\r\n4\r\n5");
        assert_eq!(s.scrollback.len(), 2);
        assert_eq!(s.line_text(0), "1");
        assert_eq!(screen_text(&s), vec!["3", "4", "5"]);
    }

    #[test]
    fn cursor_moves_and_erases() {
        let mut s = Screen::new(20, 3);
        s.feed(b"abcdef\x1b[3D\x1b[K");
        assert_eq!(s.line_text(0), "abc");
        s.feed(b"\x1b[2;5HX\x1b[1;1H\x1b[2J");
        assert_eq!(screen_text(&s), vec!["", "", ""]);
        s.feed(b"\x1b[2;3Hz");
        assert_eq!(s.line_text(1), "  z");
    }

    #[test]
    fn colours_and_titles() {
        let mut s = Screen::new(20, 2);
        s.feed(b"\x1b]0;PowerShell\x07\x1b[1;32mok\x1b[0m done");
        assert_eq!(s.title, "PowerShell");
        let spans = s.line_spans(0);
        assert_eq!(spans[0], Span { text: "ok".into(), col: 0, cells: 2, style: Style { fg: 2, bold: true, ..Style::default() } });
        assert_eq!((spans[1].text.as_str(), spans[1].col, spans[1].style), (" done", 2, Style::default()));
    }

    #[test]
    fn rich_colours() {
        let mut s = Screen::new(20, 2);
        s.feed(b"\x1b[38;5;208;48;2;1;2;3mA\x1b[38:2::255:0:16mB\x1b[49;7mC");
        let sp = s.line_spans(0);
        assert_eq!((sp[0].style.fg, sp[0].style.bg), (RGB | 0xFF8700, RGB | 0x010203));
        assert_eq!(sp[1].style.fg, RGB | 0xFF0010);
        assert!(sp[2].style.inverse && sp[2].style.bg == DEFAULT);
    }

    /// Kali's prompt contains a double-width character.
    #[test]
    fn wide_characters_keep_columns_aligned() {
        let mut s = Screen::new(20, 2);
        s.feed("a㉿b".as_bytes());
        assert_eq!(s.cx, 4);
        assert_eq!(s.line_text(0), "a㉿b");
        let cols: Vec<(usize, usize)> = s.line_spans(0).iter().map(|s| (s.col, s.cells)).collect();
        assert_eq!(cols, vec![(0, 1), (1, 2), (3, 1)]);
    }

    #[test]
    fn answers_queries_and_selects_text() {
        let mut s = Screen::new(20, 3);
        s.feed(b"hello\r\nworld\x1b[6n\x1b[c");
        assert_eq!(s.replies, b"\x1b[2;6R\x1b[?62;22c");
        assert_eq!(s.text_between((1, 3), (0, 2)), "llo\r\nwor");
        s.feed(b"\x1b[?1h\x1b[?2004h");
        assert!(s.app_cursor && s.bracketed_paste);
    }

    #[test]
    fn utf8_and_alt_screen() {
        let mut s = Screen::new(20, 2);
        s.feed("café ✓".as_bytes());
        assert_eq!(s.line_text(0), "café ✓");
        s.feed(b"\x1b[?1049hfull\x1b[?1049l");
        assert_eq!(s.line_text(0), "café ✓");
    }

    #[test]
    fn programs_get_the_mouse_when_they_ask() {
        let mut s = Screen::new(80, 24);
        assert_eq!(s.mouse_event(0, true, false, 4, 2, 0), None);
        s.feed(b"\x1b[?1000h");
        assert_eq!(s.mouse_event(0, true, false, 4, 2, 0).unwrap(), b"\x1b[M %#");
        assert_eq!(s.mouse_event(0, false, false, 4, 2, 0).unwrap(), b"\x1b[M#%#");
        assert_eq!(s.mouse_event(0, true, true, 5, 2, 0), None, "dragging wasn't asked for");
        s.feed(b"\x1b[?1002h\x1b[?1006h");
        assert_eq!(s.mouse_event(0, true, true, 5, 2, 0).unwrap(), b"\x1b[<32;6;3M");
        assert_eq!(s.mouse_event(2, false, false, 5, 2, 16).unwrap(), b"\x1b[<18;6;3m");
        assert_eq!(s.mouse_event(64, true, false, 0, 0, 0).unwrap(), b"\x1b[<64;1;1M");
        assert_eq!(s.mouse_event(3, true, true, 5, 2, 0), None);
        s.feed(b"\x1b[?1003h");
        assert_eq!(s.mouse_event(3, true, true, 5, 2, 0).unwrap(), b"\x1b[<35;6;3M");
        assert_eq!(s.mouse_event(0, true, false, 80, 2, 0), None, "outside");
        s.feed(b"\x1b[?1003l");
        assert_eq!(s.mouse_event(0, true, false, 4, 2, 0), None);
    }

    #[test]
    fn resize_keeps_content() {
        let mut s = Screen::new(10, 5);
        s.feed(b"a\r\nb\r\nc\r\nd");
        s.resize(12, 3);
        assert_eq!(screen_text(&s), vec!["b", "c", "d"]);
        assert_eq!(s.line_text(0), "a");
    }
}
