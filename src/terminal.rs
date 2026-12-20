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
pub const RECOVERY_BYTES: usize = 2 * MIB;
const MIB: usize = 1024 * 1024;

pub fn history_bytes(cols: u32, rows: u32, history: u32, archive_mib: u32) -> u64 {
    let cols = cols.clamp(2, 500) as usize;
    let rows = rows.clamp(1, 250) as usize;
    let grid_row = size_of::<alacritty_terminal::grid::Row<Cell>>() + cols * size_of::<Cell>();
    let display_row = size_of::<Row>() + cols * (size_of::<Glyph>() + 4);
    let grid = (history.clamp(2048, 8192) as usize + 2 * rows) * grid_row;
    (grid + rows * display_row + archive_mib.clamp(4, 16) as usize * MIB) as u64
}

pub struct Screen {
    term: Term<Replies>,
    parser: Processor,
    previous: String,
    history: usize,
    archive_bytes: usize,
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
            history: HISTORY,
            archive_bytes: 4 * MIB,
            bytes: 0,
        }
    }
    pub fn set_limits(&mut self, lines: u32, mib: u32) {
        let history = lines.clamp(2048, 8192) as usize;
        if history != self.history {
            self.history = history;
            self.term.set_options(Config {
                scrolling_history: history,
                ..Default::default()
            });
        }
        self.archive_bytes = mib.clamp(4, 16) as usize * MIB;
        self.trim_previous();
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
    pub fn previous(&self, index: u32) -> crate::ffi::HistoryPage {
        const PAGE: usize = 64 * 1024;
        let text = &self.previous;
        let offset = index as usize * PAGE;
        let start = text.ceil_char_boundary(offset);
        let end = text.ceil_char_boundary(offset + PAGE);
        crate::ffi::HistoryPage {
            text: text[start..end].to_owned(),
            pages: text.len().div_ceil(PAGE) as u32,
        }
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
            let mut text = String::with_capacity(grid.columns());
            for x in 0..grid.columns() {
                let c = &row[Column(x)];
                if c.flags
                    .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
                {
                    continue;
                }
                let start = text.len();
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
                    start,
                    len: text.len() - start,
                    fg,
                    bg,
                    wide: c.flags.contains(Flags::WIDE_CHAR),
                    bold: c.flags.contains(Flags::BOLD),
                    underline: c.flags.contains(Flags::UNDERLINE),
                });
            }
            changes.push(Row {
                y: y as i32,
                text,
                cells,
            });
        }
        Frame {
            changes,
            rows: rows as u32,
            x: view.cursor.point.column.0 as i32,
            y: view.cursor.point.line.0 + view.display_offset as i32,
            cursor: view.cursor.shape != CursorShape::Hidden,
            bytes: self.bytes,
            offset: view.display_offset as u32,
            full: self.term.history_size() >= self.history,
        }
    }
    fn record_line(&self, y: i32) -> String {
        let grid = self.term.grid();
        let row = &grid[Line(y)];
        let mut line = String::new();
        for x in 0..grid.columns() {
            append(&mut line, &row[Column(x)])
        }
        if !row[grid.last_column()].flags.contains(Flags::WRAPLINE) {
            line.truncate(line.trim_end().len());
            line.push('\n');
        }
        line
    }
    pub fn received(&self) -> u64 {
        self.bytes
    }
    pub fn recent_output(&self) -> String {
        let grid = self.term.grid();
        let mut lines = Vec::new();
        let mut space = RECOVERY_BYTES;
        for y in (grid.topmost_line().0..=grid.bottommost_line().0).rev() {
            let mut line = self.record_line(y);
            if lines.is_empty() && line.trim().is_empty() {
                continue;
            }
            if line.len() > space {
                let start = line.ceil_char_boundary(line.len() - space);
                line.drain(..start);
                lines.push(line);
                break;
            }
            space -= line.len();
            lines.push(line);
            if lines.len() == 2000 || space == 0 {
                break;
            }
        }
        lines.reverse();
        lines.concat()
    }
    pub fn record(&self) -> String {
        let mut s = self.previous.clone();
        let grid = self.term.grid();
        for y in grid.topmost_line().0..=grid.bottommost_line().0 {
            s.push_str(&self.record_line(y));
        }
        s.truncate(s.trim_end().len());
        s.push('\n');
        s
    }
    pub fn set_restored(&mut self, text: String) {
        use zeroize::Zeroize;
        self.previous.zeroize();
        self.previous = text;
    }
    pub fn remember(&mut self, text: String, marker: &str) {
        self.previous = format!("{text}\n--- {marker} ---\n");
        self.trim_previous();
    }
    fn trim_previous(&mut self) {
        const NOTICE: &str = "[older output discarded]\n";
        if self.previous.len() > self.archive_bytes {
            let mut cut = self.previous.len() - self.archive_bytes + NOTICE.len();
            while !self.previous.is_char_boundary(cut) {
                cut += 1
            }
            self.previous = format!("{NOTICE}{}", &self.previous[cut..]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recovery_keeps_only_recent_visible_rows() {
        let mut screen = Screen::new(Size(40, 4), None);
        screen.remember("unrelated".into(), "prior");
        screen.feed(b"old\r\n");
        screen.feed(&b"row\r\n".repeat(1999));
        screen.feed("한글\x1b[8mhidden\x1b[0m".as_bytes());
        let text = screen.recent_output();
        assert_eq!(text.lines().count(), 2000);
        assert!(text.starts_with("row\n") && text.ends_with("한글\n"));
        assert!(!text.contains("old") && !text.contains("hidden") && !text.contains("prior"));
        let mut wide = Screen::new(Size(500, 4), None);
        let row = format!("{}\r\n", "⠿".repeat(499));
        wide.feed(row.repeat(1500).as_bytes());
        let full = wide.recent_output();
        assert!((RECOVERY_BYTES - 3..=RECOVERY_BYTES).contains(&full.len()));
        assert!(full.ends_with("⠿\n"));
    }
    #[test]
    fn history_estimate_scales_with_dimensions_and_archive() {
        let typical = history_bytes(120, 40, 2048, 4);
        assert_eq!(
            history_bytes(120, 40, 2048, 16) - typical,
            (12 * MIB) as u64
        );
        assert!(history_bytes(200, 40, 2048, 4) > typical);
        assert!(history_bytes(120, 80, 2048, 4) > typical);
        let max = history_bytes(500, 250, 8192, 16);
        assert_eq!(max, history_bytes(u32::MAX, u32::MAX, u32::MAX, u32::MAX));
        assert!(max * 512 > u32::MAX as u64);
        eprintln!("History estimate 120x40 default {typical}, 500x250 maximum {max} bytes");
    }
    #[test]
    fn configurable_history_and_utf8_archive() {
        let mut screen = Screen::new(Size(8, 3), None);
        screen.set_limits(8192, 16);
        screen.feed(&b"x\r\n".repeat(8300));
        assert_eq!(screen.term.history_size(), 8192);
        screen.remember("한".repeat(2 * MIB), "test");
        assert!(screen.previous.len() > 4 * MIB);
        screen.scroll(99999);
        assert_eq!(screen.snapshot().offset, 8192);
        screen.set_limits(2048, 4);
        assert_eq!(screen.term.history_size(), 2048);
        assert!(screen.previous.len() <= 4 * MIB);
        assert!(screen.previous.starts_with("[older output discarded]"));
        assert!(screen.previous.ends_with("--- test ---\n"));
        let pages = screen.previous(0).pages;
        assert!(pages > 1 && screen.previous(pages).text.is_empty());
        let joined: String = (0..pages).map(|i| screen.previous(i).text).collect();
        assert_eq!(joined, screen.previous);

        assert!(screen.snapshot().offset <= 2048);
    }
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
        let row = &frame.changes[0];
        let slices: Vec<_> = row
            .cells
            .iter()
            .take(4)
            .map(|g| &row.text[g.start..g.start + g.len])
            .collect();
        assert_eq!(slices, ["한", "글", "中", "e\u{301}"]);
        assert!(screen.snapshot().changes.len() < 4);
        screen.feed(b"\x1b[?1049hALT\x1b[?1049l");
        assert!(screen.record().contains("한글"));
    }
}
