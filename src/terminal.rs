use crate::ffi::{Frame, Glyph, Row};
use alacritty_terminal::{
    event::{Event, EventListener},
    grid::{Dimensions, Scroll},
    index::{Column, Line},
    term::{
        Config, Term, TermDamage, TermMode,
        cell::{Cell, Flags},
    },
    vte::ansi::{Color, CursorShape, Processor},
};
use tokio::sync::mpsc;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Size(pub u32, pub u32);
impl Dimensions for Size {
    fn columns(&self) -> usize {
        self.0 as usize
    }
    fn screen_lines(&self) -> usize {
        self.1 as usize
    }
    fn total_lines(&self) -> usize {
        self.screen_lines()
    }
}

struct Replies(Option<mpsc::Sender<Vec<u8>>>);
impl EventListener for Replies {
    fn send_event(&self, event: Event) {
        if let (Some(tx), Event::PtyWrite(s)) = (&self.0, event) {
            let _ = tx.try_send(s.into_bytes());
        }
    }
}
const HISTORY: usize = 2048;
const ARCHIVE_BYTES: usize = 4 * 1024 * 1024;

pub struct Screen {
    term: Term<Replies>,
    parser: Processor,
    previous: String,
    bytes: u64,
}

fn color(c: Color) -> u32 {
    match c {
        Color::Named(n) => n as u32,
        Color::Indexed(n) => n as u32,
        Color::Spec(rgb) => {
            0xff000000 | ((rgb.r as u32) << 16) | ((rgb.g as u32) << 8) | rgb.b as u32
        }
    }
}
fn append(s: &mut String, c: &Cell) {
    if !c
        .flags
        .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
    {
        if c.flags.contains(Flags::HIDDEN) {
            s.push(' ');
            return;
        }
        s.push(c.c);
        if let Some(marks) = c.zerowidth() {
            s.extend(marks)
        }
    }
}
impl Screen {
    pub fn new(size: Size, replies: Option<mpsc::Sender<Vec<u8>>>) -> Self {
        let cfg = Config {
            scrolling_history: HISTORY,
            ..Default::default()
        };
        Self {
            term: Term::new(cfg, &size, Replies(replies)),
            parser: Processor::new(),
            previous: String::new(),
            bytes: 0,
        }
    }
    pub fn feed(&mut self, data: &[u8]) {
        self.parser.advance(&mut self.term, data);
        self.bytes += data.len() as u64;
    }
    pub fn resize(&mut self, size: Size) {
        self.term.resize(size)
    }
    pub fn scroll(&mut self, delta: i32) {
        self.term.scroll_display(Scroll::Delta(delta))
    }
    pub fn mode(&self) -> TermMode {
        *self.term.mode()
    }
    pub fn previous(&self) -> String {
        self.previous.clone()
    }
    pub fn snapshot(&mut self) -> Frame {
        let rows = self.term.screen_lines();
        let lines: Vec<usize> = match self.term.damage() {
            TermDamage::Full => (0..rows).collect(),
            TermDamage::Partial(it) => it.map(|dirty| dirty.line).collect(),
        };
        self.term.reset_damage();
        let view = self.term.renderable_content();
        let grid = self.term.grid();
        let mut changes = Vec::with_capacity(lines.len());
        for y in lines {
            let row = &grid[Line(y as i32 - view.display_offset as i32)];
            let mut cells = Vec::with_capacity(grid.columns());
            for x in 0..grid.columns() {
                let c = &row[Column(x)];
                if c.flags
                    .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
                {
                    continue;
                }
                let mut text = String::new();
                if !c.flags.contains(Flags::HIDDEN) {
                    append(&mut text, c)
                }
                let (mut fg, mut bg) = (color(c.fg), color(c.bg));
                if c.flags.contains(Flags::INVERSE) {
                    std::mem::swap(&mut fg, &mut bg)
                }
                cells.push(Glyph {
                    x: x as i32,
                    y: y as i32,
                    text,
                    fg,
                    bg,
                    wide: c.flags.contains(Flags::WIDE_CHAR),
                    bold: c.flags.contains(Flags::BOLD),
                    underline: c.flags.contains(Flags::UNDERLINE),
                });
            }
            changes.push(Row { y: y as i32, cells });
        }
        Frame {
            changes,
            rows: rows as u32,
            x: view.cursor.point.column.0 as i32,
            y: view.cursor.point.line.0 + view.display_offset as i32,
            cursor: view.cursor.shape != CursorShape::Hidden,
            bytes: self.bytes,
            offset: view.display_offset as u32,
            full: self.term.history_size() >= HISTORY,
        }
    }
    pub fn record(&self) -> String {
        let mut s = self.previous.clone();
        let grid = self.term.grid();
        for y in grid.topmost_line().0..=grid.bottommost_line().0 {
            let row = &grid[Line(y)];
            let mut line = String::new();
            for x in 0..grid.columns() {
                append(&mut line, &row[Column(x)])
            }
            if row[grid.last_column()].flags.contains(Flags::WRAPLINE) {
                s.push_str(&line)
            } else {
                s.push_str(line.trim_end());
                s.push('\n');
            }
        }
        s.truncate(s.trim_end().len());
        s.push('\n');
        s
    }
    pub fn remember(&mut self, mut text: String, marker: &str) {
        if text.len() > ARCHIVE_BYTES {
            let mut cut = text.len() - ARCHIVE_BYTES;
            while !text.is_char_boundary(cut) {
                cut += 1
            }
            text = format!("[older output discarded]\n{}", &text[cut..]);
        }
        self.previous = format!("{text}\n--- {marker} ---\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fragmented_utf8_and_escape() {
        let mut screen = Screen::new(Size(40, 4), None);
        for b in "\x1b[31m한글中e\u{301}".as_bytes() {
            screen.feed(&[*b]);
        }
        assert_eq!(screen.record(), "한글中e\u{301}\n");
        let frame = screen.snapshot();
        assert_eq!(frame.changes[0].cells[0].fg, 1);
        assert!(frame.changes[0].cells[0].wide);
        assert!(screen.snapshot().changes.len() < 4);
        screen.feed(b"\x1b[?1049hALT\x1b[?1049l");
        assert!(screen.record().contains("한글"));
    }
}
