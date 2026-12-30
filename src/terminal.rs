use crate::{
    ffi::{Frame, Glyph, Row},
    highlight::{self, HighlightRules},
};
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
const MAX_CELL_ZEROWIDTH: usize = 16;
const MAX_OSC_BYTES: usize = 16 * 1024;
const MAX_OSC_BUFFER_BYTES: usize = 64 * 1024;
const FEED_CHUNK_BYTES: usize = 4096;

#[derive(Clone, Copy, PartialEq, Eq)]
enum OscState {
    Normal,
    Esc,
    InString { osc: bool, len: usize },
    InStringEsc { osc: bool, len: usize },
    DropString { osc: bool },
    DropStringEsc { osc: bool },
}

struct OscCap {
    state: OscState,
}

impl OscCap {
    fn new() -> Self {
        Self {
            state: OscState::Normal,
        }
    }

    fn filter(&mut self, data: &[u8], out: &mut Vec<u8>) -> bool {
        out.clear();
        if self.state == OscState::Normal
            && !data
                .iter()
                .any(|&b| b == 0x1b || matches!(b, 0x90 | 0x98 | 0x9d | 0x9e | 0x9f))
        {
            return false;
        }
        out.reserve(data.len());
        for &b in data {
            match self.state {
                OscState::Normal => match b {
                    0x1b => {
                        self.state = OscState::Esc;
                        out.push(b);
                    }
                    0x9d => {
                        self.state = OscState::InString { osc: true, len: 0 };
                        out.push(b);
                    }
                    0x90 | 0x98 | 0x9e | 0x9f => {
                        self.state = OscState::InString { osc: false, len: 0 };
                        out.push(b);
                    }
                    _ => out.push(b),
                },
                OscState::Esc => {
                    self.state = match b {
                        b']' => OscState::InString { osc: true, len: 0 },
                        b'P' | b'_' | b'^' | b'X' => OscState::InString { osc: false, len: 0 },
                        0x1b => OscState::Esc,
                        _ => OscState::Normal,
                    };
                    out.push(b);
                }
                OscState::InString { osc, len } => match b {
                    0x07 if osc => {
                        self.state = OscState::Normal;
                        out.push(b);
                    }
                    0x18 | 0x1a | 0x9c => {
                        self.state = OscState::Normal;
                        out.push(b);
                    }
                    0x1b => {
                        self.state = OscState::InStringEsc { osc, len };
                        out.push(b);
                    }
                    _ if len < MAX_OSC_BYTES => {
                        self.state = OscState::InString { osc, len: len + 1 };
                        out.push(b);
                    }
                    _ => {
                        self.state = OscState::DropString { osc };
                        // Abort vte's in-progress OSC/DCS buffer immediately via CAN.
                        out.push(0x18);
                    }
                },
                OscState::InStringEsc { osc, len } => match b {
                    b'\\' => {
                        self.state = OscState::Normal;
                        out.push(b);
                    }
                    0x18 | 0x1a => {
                        self.state = OscState::Normal;
                        out.push(b);
                    }
                    0x1b => {
                        self.state = OscState::InStringEsc { osc, len };
                        out.push(b);
                    }
                    b']' => {
                        self.state = OscState::InString { osc: true, len: 0 };
                        out.push(b);
                    }
                    b'P' | b'_' | b'^' | b'X' => {
                        self.state = OscState::InString { osc: false, len: 0 };
                        out.push(b);
                    }
                    _ => {
                        self.state = OscState::Normal;
                        out.push(b);
                    }
                },
                OscState::DropString { osc } => match b {
                    0x07 if osc => self.state = OscState::Normal,
                    0x18 | 0x1a | 0x9c => self.state = OscState::Normal,
                    0x1b => self.state = OscState::DropStringEsc { osc },
                    _ => {}
                },
                OscState::DropStringEsc { osc } => match b {
                    b'\\' => self.state = OscState::Normal,
                    0x18 | 0x1a => self.state = OscState::Normal,
                    0x1b => self.state = OscState::DropStringEsc { osc },
                    b']' => {
                        self.state = OscState::InString { osc: true, len: 0 };
                        out.push(0x1b);
                        out.push(b);
                    }
                    b'P' | b'_' | b'^' | b'X' => {
                        self.state = OscState::InString { osc: false, len: 0 };
                        out.push(0x1b);
                        out.push(b);
                    }
                    _ => {
                        self.state = OscState::Normal;
                        out.push(0x1b);
                        out.push(b);
                    }
                },
            }
        }
        true
    }
}

fn cap_cell_zerowidth(cell: &mut Cell) {
    if let Some(zw) = cell.zerowidth()
        && zw.len() > MAX_CELL_ZEROWIDTH
    {
        let kept: Vec<char> = zw.iter().copied().take(MAX_CELL_ZEROWIDTH).collect();
        let underline_color = cell.underline_color();
        let hyperlink = cell.hyperlink();
        let mut trimmed = Cell {
            c: cell.c,
            fg: cell.fg,
            bg: cell.bg,
            flags: cell.flags,
            extra: None,
        };
        for ch in kept {
            trimmed.push_zerowidth(ch);
        }
        if underline_color.is_some() {
            trimmed.set_underline_color(underline_color);
        }
        if hyperlink.is_some() {
            trimmed.set_hyperlink(hyperlink);
        }
        *cell = trimmed;
    }
}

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
    osc_cap: OscCap,
    osc_buf: Vec<u8>,
    previous: String,
    history: usize,
    archive_bytes: usize,
    bytes: u64,
    highlight: HighlightRules,
    highlight_dirty: bool,
    last_alt: bool,
    last_bytes: u64,
    last_wrapped: Vec<bool>,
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
            s.extend(marks.iter().copied().take(MAX_CELL_ZEROWIDTH))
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
            osc_cap: OscCap::new(),
            osc_buf: Vec::new(),
            previous: String::new(),
            history: HISTORY,
            archive_bytes: 4 * MIB,
            bytes: 0,
            highlight: HighlightRules::default(),
            highlight_dirty: false,
            last_alt: false,
            last_bytes: 0,
            last_wrapped: Vec::new(),
        }
    }
    pub fn set_highlight(&mut self, rules: HighlightRules) {
        if self.highlight != rules {
            self.highlight = rules;
            self.highlight_dirty = true;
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
        let input = if self.osc_cap.filter(data, &mut self.osc_buf) {
            self.osc_buf.as_slice()
        } else {
            data
        };
        for chunk in input.chunks(FEED_CHUNK_BYTES) {
            // ASCII cannot finish a split UTF-8 mark, but it can flush buffered
            // Unicode during synchronized updates or expose the other screen.
            let needs_cap = !chunk.is_ascii() || self.sync_deadline().is_some();
            let alt = self.term.mode().contains(TermMode::ALT_SCREEN);
            self.parser.advance(&mut self.term, chunk);
            if needs_cap || alt != self.term.mode().contains(TermMode::ALT_SCREEN) {
                Self::cap_screen_zerowidth(&mut self.term);
            }
        }
        if self.osc_buf.capacity() > MAX_OSC_BUFFER_BYTES {
            self.osc_buf = Vec::new();
        }
        self.bytes += data.len() as u64;
    }
    fn cap_screen_zerowidth(term: &mut Term<Replies>) {
        let rows = term.screen_lines();
        let cols = term.columns();
        let grid = term.grid_mut();
        for y in 0..rows {
            let row = &mut grid[Line(y as i32)];
            for x in 0..cols {
                let cell = &mut row[Column(x)];
                if cell.extra.is_some() {
                    cap_cell_zerowidth(cell);
                }
            }
        }
    }
    pub fn sync_deadline(&self) -> Option<std::time::Instant> {
        self.parser.sync_timeout().sync_timeout()
    }
    pub fn flush_sync(&mut self) -> bool {
        if self.parser.sync_timeout().sync_timeout().is_some() {
            self.parser.stop_sync(&mut self.term);
            Self::cap_screen_zerowidth(&mut self.term);
            true
        } else {
            false
        }
    }
    pub fn resize(&mut self, size: Size) {
        self.term.resize(size);
        // Growing the grid can bring previously scrolled cells back into view.
        Self::cap_screen_zerowidth(&mut self.term);
    }
    pub fn scroll(&mut self, delta: i32) {
        self.term.scroll_display(Scroll::Delta(delta))
    }
    pub fn selected_text(
        &self,
        start_line: i32,
        start_col: i32,
        end_line: i32,
        end_col: i32,
    ) -> String {
        self.selected_text_limited(
            start_line,
            start_col,
            end_line,
            end_col,
            usize::MAX,
            usize::MAX,
        )
    }
    pub fn selected_text_limited(
        &self,
        start_line: i32,
        start_col: i32,
        end_line: i32,
        end_col: i32,
        max_lines: usize,
        max_bytes: usize,
    ) -> String {
        let grid = self.term.grid();
        let top = grid.topmost_line().0;
        let bot = grid.bottommost_line().0;
        let cols = grid.columns();
        if cols == 0 || max_lines == 0 || max_bytes == 0 {
            return String::new();
        }
        let (sl, sc, el, ec) = if (start_line, start_col) <= (end_line, end_col) {
            (start_line, start_col, end_line, end_col)
        } else {
            (end_line, end_col, start_line, start_col)
        };
        if el < top || sl > bot {
            return String::new();
        }
        let first_y = sl.max(top);
        let last_y = el.min(bot);
        let max_col = (cols - 1) as i32;
        let mut out = String::new();
        let mut logical_lines = 0usize;
        for gy in first_y..=last_y {
            let row = &grid[Line(gy)];
            let c0 = if gy == sl {
                sc.clamp(0, max_col) as usize
            } else {
                0
            };
            let c1 = if gy == el {
                ec.clamp(0, max_col) as usize
            } else {
                cols - 1
            };
            let mut line = String::new();
            for x in 0..cols {
                let c = &row[Column(x)];
                if c.flags
                    .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
                {
                    continue;
                }
                let x_end = if c.flags.contains(Flags::WIDE_CHAR) {
                    x + 1
                } else {
                    x
                };
                if x_end >= c0 && x <= c1 {
                    append(&mut line, c);
                    if out.len().saturating_add(line.len()) >= max_bytes {
                        break;
                    }
                }
            }
            let wrapped = gy < last_y
                && c1 == cols - 1
                && row[grid.last_column()].flags.contains(Flags::WRAPLINE);
            if !wrapped && (gy < last_y || c1 == cols - 1) {
                let trimmed = line.trim_end_matches(' ').len();
                line.truncate(trimmed);
            }
            let avail = max_bytes.saturating_sub(out.len());
            if line.len() > avail {
                let cut = line.floor_char_boundary(avail);
                out.push_str(&line[..cut]);
                break;
            }
            out.push_str(&line);
            if !wrapped {
                logical_lines += 1;
                if logical_lines >= max_lines {
                    break;
                }
                if gy < last_y {
                    if out.len() >= max_bytes {
                        break;
                    }
                    out.push('\n');
                }
            } else if out.len() >= max_bytes {
                break;
            }
        }
        out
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
        if self
            .parser
            .sync_timeout()
            .sync_timeout()
            .is_some_and(|deadline| deadline <= std::time::Instant::now())
        {
            self.parser.stop_sync(&mut self.term);
            Self::cap_screen_zerowidth(&mut self.term);
        }
        let rows = self.term.screen_lines();
        let alt = self.term.mode().contains(TermMode::ALT_SCREEN);
        let force_full = self.highlight_dirty || alt != self.last_alt;
        self.highlight_dirty = false;
        self.last_alt = alt;
        let mut lines: Vec<usize> = if force_full {
            (0..rows).collect()
        } else {
            match self.term.damage() {
                TermDamage::Full => (0..rows).collect(),
                TermDamage::Partial(it) => it.map(|dirty| dirty.line).collect(),
            }
        };
        self.term.reset_damage();
        let view = self.term.renderable_content();
        let grid = self.term.grid();
        let offset = view.display_offset as i32;
        let top_grid = grid.topmost_line().0;
        let bot_grid = grid.bottommost_line().0;
        let wraps = |gy: i32| -> bool {
            gy >= top_grid
                && gy <= bot_grid
                && grid[Line(gy)][grid.last_column()]
                    .flags
                    .contains(Flags::WRAPLINE)
        };
        let vis_top = -offset;
        let vis_bot = rows as i32 - 1 - offset;
        let cols = grid.columns().max(1);
        let extra_above = (16_384usize.div_ceil(cols) + 1) as i32;
        let extra_below = (68usize.div_ceil(cols) + 1) as i32;
        let logical_bounds = |gy: i32| -> (i32, i32) {
            let mut first = gy;
            let mut off_above = 0;
            while first > top_grid && wraps(first - 1) {
                if first - 1 < vis_top {
                    if off_above >= extra_above {
                        break;
                    }
                    off_above += 1;
                }
                first -= 1;
            }
            let mut last = gy;
            let mut off_below = 0;
            while last < bot_grid && wraps(last) {
                if last + 1 > vis_bot {
                    if off_below >= extra_below {
                        break;
                    }
                    off_below += 1;
                }
                last += 1;
            }
            (first, last)
        };
        let apply_highlight = !alt && self.highlight.enabled && !self.highlight.is_empty();
        let bytes_changed = self.bytes != self.last_bytes;
        self.last_bytes = self.bytes;
        if apply_highlight
            && offset > 0
            && bytes_changed
            && rows > 0
            && (wraps(vis_bot) || self.last_wrapped.get(rows - 1).copied().unwrap_or(false))
        {
            lines.push(rows - 1);
        }
        if lines.is_empty() {
            let frame = Frame {
                changes: Vec::new(),
                rows: rows as u32,
                x: view.cursor.point.column.0 as i32,
                y: view.cursor.point.line.0 + view.display_offset as i32,
                cursor: view.cursor.shape != CursorShape::Hidden,
                bytes: self.bytes,
                offset: view.display_offset as u32,
                full: self.term.history_size() >= self.history,
                alt_screen: alt,
            };
            drop(view);
            return frame;
        }
        let target_rows: Vec<usize> = if apply_highlight {
            let mut set = std::collections::BTreeSet::new();
            let mut add_logical = |sy: usize| {
                let (first, last) = logical_bounds(sy as i32 - offset);
                for gy in first..=last {
                    let vis = gy + offset;
                    if vis >= 0 && (vis as usize) < rows {
                        set.insert(vis as usize);
                    }
                }
            };
            for y in lines {
                if y >= rows {
                    continue;
                }
                add_logical(y);
                // If this row previously wrapped into following rows and that wrap broke,
                // re-evaluate the detached continuation rows so stale highlights are cleared.
                if self.last_wrapped.get(y).copied().unwrap_or(false) && !wraps(y as i32 - offset) {
                    let mut next = y + 1;
                    while next < rows {
                        add_logical(next);
                        if !self.last_wrapped.get(next).copied().unwrap_or(false) {
                            break;
                        }
                        next += 1;
                    }
                }
            }
            set.into_iter().collect()
        } else {
            lines
        };
        let cur_wrapped: Vec<bool> = if apply_highlight {
            (0..rows).map(|sy| wraps(sy as i32 - offset)).collect()
        } else {
            Vec::new()
        };
        let mut changes = Vec::with_capacity(target_rows.len());
        let build_row = |sy: usize, logical: Option<&mut String>| -> (Row, Vec<(usize, usize)>) {
            let gy = sy as i32 - offset;
            let row = &grid[Line(gy)];
            let mut cells = Vec::with_capacity(grid.columns());
            let mut text = String::with_capacity(grid.columns());
            let track_ranges = logical.is_some();
            let mut ranges = if track_ranges {
                Vec::with_capacity(grid.columns())
            } else {
                Vec::new()
            };
            let mut logical = logical;
            for x in 0..grid.columns() {
                let c = &row[Column(x)];
                if c.flags
                    .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
                {
                    continue;
                }
                let start = text.len();
                let m_start = logical.as_ref().map_or(0, |s| s.len());
                if c.flags.contains(Flags::HIDDEN) {
                    if let Some(buf) = logical.as_deref_mut()
                        && buf.len() < highlight::MAX_LINE_BYTES
                    {
                        buf.push(' ');
                    }
                } else {
                    append(&mut text, c);
                    if let Some(buf) = logical.as_deref_mut()
                        && buf.len().saturating_add(text.len() - start) <= highlight::MAX_LINE_BYTES
                    {
                        buf.push_str(&text[start..]);
                    }
                }
                let m_end = logical.as_ref().map_or(0, |s| s.len());
                let (mut fg, mut bg) = (color(c.fg), color(c.bg));
                let inverse = c.flags.contains(Flags::INVERSE);
                if inverse {
                    std::mem::swap(&mut fg, &mut bg)
                }
                cells.push(Glyph {
                    x: x as i32,
                    y: sy as i32,
                    start,
                    len: text.len() - start,
                    fg,
                    bg,
                    wide: c.flags.contains(Flags::WIDE_CHAR),
                    bold: c.flags.contains(Flags::BOLD),
                    underline: c.flags.contains(Flags::UNDERLINE),
                    inverse,
                    highlight: highlight::NONE,
                });
                if track_ranges {
                    ranges.push((m_start, m_end));
                }
            }
            (
                Row {
                    y: sy as i32,
                    text,
                    tag: highlight::NONE,
                    cells,
                },
                ranges,
            )
        };
        let mut idx = 0;
        while idx < target_rows.len() {
            let sy = target_rows[idx];
            if !apply_highlight {
                let (row, _) = build_row(sy, None);
                changes.push(row);
                idx += 1;
                continue;
            }
            let (first, last) = logical_bounds(sy as i32 - offset);
            let mut logical =
                String::with_capacity(cols.saturating_mul((last - first + 1) as usize));
            let mut group: Vec<(Row, Vec<(usize, usize)>)> = Vec::new();
            for gy in first..=last {
                let vis = gy + offset;
                if vis >= 0 && idx < target_rows.len() && target_rows[idx] == vis as usize {
                    group.push(build_row(vis as usize, Some(&mut logical)));
                    idx += 1;
                } else {
                    let row = &grid[Line(gy)];
                    for x in 0..grid.columns() {
                        let c = &row[Column(x)];
                        if c.flags
                            .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
                        {
                            continue;
                        }
                        if logical.len() >= highlight::MAX_LINE_BYTES {
                            break;
                        }
                        if c.flags.contains(Flags::HIDDEN) {
                            logical.push(' ');
                        } else {
                            append(&mut logical, c);
                        }
                    }
                }
            }
            let (_, spans) = highlight::match_line(&logical, &self.highlight);
            for (mut row, ranges) in group {
                if !spans.is_empty() {
                    let mut span_idx = 0;
                    let mut row_tag = highlight::NONE;
                    for (g, &(m_start, m_end)) in row.cells.iter_mut().zip(ranges.iter()) {
                        if g.len == 0 || m_start == m_end {
                            continue;
                        }
                        while span_idx < spans.len() && spans[span_idx].1 <= m_start {
                            span_idx += 1;
                        }
                        if span_idx < spans.len()
                            && m_start < spans[span_idx].1
                            && spans[span_idx].0 < m_end
                        {
                            g.highlight = spans[span_idx].2;
                            row_tag = row_tag.max(g.highlight);
                        }
                    }
                    row.tag = row_tag;
                }
                changes.push(row);
            }
        }
        let frame = Frame {
            changes,
            rows: rows as u32,
            x: view.cursor.point.column.0 as i32,
            y: view.cursor.point.line.0 + view.display_offset as i32,
            cursor: view.cursor.shape != CursorShape::Hidden,
            bytes: self.bytes,
            offset: view.display_offset as u32,
            full: self.term.history_size() >= self.history,
            alt_screen: alt,
        };
        drop(view);
        self.last_wrapped = cur_wrapped;
        frame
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
    pub fn ai_recent_output(&self, max_lines: u32) -> crate::ffi::AiExtract {
        let limit = max_lines.clamp(1, crate::ai::MAX_LINES) as usize;
        let byte_budget = crate::ai::MAX_BYTES + 4096;
        let grid = self.term.grid();
        let mut chunks: Vec<String> = Vec::new();
        let mut bytes = 0usize;
        let mut logical_lines = 0usize;
        let mut hit_top_early = false;
        let top = grid.topmost_line().0;
        let bottom = grid.bottommost_line().0;
        for y in (top..=bottom).rev() {
            let line = self.record_line(y);
            if chunks.is_empty() && line.trim().is_empty() {
                continue;
            }
            let ends_logical = line.ends_with('\n');
            if ends_logical {
                if logical_lines > limit {
                    hit_top_early = true;
                    break;
                }
                logical_lines += 1;
            } else if chunks.is_empty() {
                logical_lines = 1;
            }
            bytes += line.len();
            chunks.push(line);
            if bytes >= byte_budget && y > top {
                hit_top_early = true;
                break;
            }
        }
        chunks.reverse();
        let mut raw = chunks.concat();
        raw.truncate(raw.trim_end().len());
        let mut extracted = crate::ai::sanitize_and_cap(&raw, max_lines);
        if hit_top_early {
            extracted.truncated = true;
        }
        extracted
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
    #[test]
    fn highlight_t09_split_packet_alt_screen_and_original_record() {
        let mut screen = Screen::new(Size(80, 6), None);
        screen.feed(b"warning \x1b[31mERROR\x1b[0m CAU");
        screen.feed(b"TION warningsample\r\n");
        screen.feed("[경고] 실패\r\n".as_bytes());
        let record_with_hl = screen.record();
        let frame = screen.snapshot();
        let row0 = frame.changes.iter().find(|r| r.y == 0).unwrap();
        assert_eq!(row0.tag, highlight::ERROR);
        let highlighted = |row: &Row, needle: &str| -> Vec<u8> {
            let start = row.text.find(needle).unwrap();
            let end = start + needle.len();
            row.cells
                .iter()
                .filter(|g| g.len > 0 && g.start >= start && g.start + g.len <= end)
                .map(|g| g.highlight)
                .collect()
        };
        assert!(
            highlighted(row0, "warning")
                .iter()
                .all(|&h| h == highlight::WARN)
        );
        assert!(
            highlighted(row0, "ERROR")
                .iter()
                .all(|&h| h == highlight::ERROR)
        );
        assert!(
            highlighted(row0, "CAUTION")
                .iter()
                .all(|&h| h == highlight::WARN)
        );
        assert!(
            highlighted(row0, "warningsample")
                .iter()
                .all(|&h| h == highlight::NONE)
        );
        let err_pos = row0.text.find("ERROR").unwrap();
        let err_cell = row0.cells.iter().find(|g| g.start == err_pos).unwrap();
        assert_eq!(err_cell.fg, 1);

        let row1 = frame.changes.iter().find(|r| r.y == 1).unwrap();
        assert_eq!(row1.tag, highlight::ERROR);
        assert!(
            highlighted(row1, "경고")
                .iter()
                .all(|&h| h == highlight::WARN)
        );
        assert!(
            highlighted(row1, "실패")
                .iter()
                .all(|&h| h == highlight::ERROR)
        );

        // Alternate screen (vim/top) disables keyword highlighting automatically.
        screen.feed(b"\x1b[?1049hCRITICAL ERROR warning");
        let alt_frame = screen.snapshot();
        assert!(alt_frame.alt_screen && screen.snapshot().alt_screen);
        assert!(alt_frame.changes.iter().all(|r| r.tag == highlight::NONE));
        assert!(
            alt_frame
                .changes
                .iter()
                .flat_map(|r| &r.cells)
                .all(|g| g.highlight == highlight::NONE)
        );
        screen.feed(b"\x1b[?1049l");
        let restored = screen.snapshot();
        assert!(!restored.alt_screen);
        assert_eq!(
            restored.changes.iter().find(|r| r.y == 0).unwrap().tag,
            highlight::ERROR
        );

        // Toggling highlight off never alters recorded output.
        screen.set_highlight(HighlightRules::new(false, "", "", ""));
        assert_eq!(screen.record(), record_with_hl);
        let off = screen.snapshot();
        assert!(off.changes.iter().all(|r| r.tag == highlight::NONE));
    }
    #[test]
    fn highlight_respects_wrapline_and_hidden_cells() {
        let mut screen = Screen::new(Size(8, 6), None);
        screen.feed(b"12345 CA");
        let _ = screen.snapshot();
        screen.feed(b"UTION\r\n");
        let wrapped = screen.snapshot();
        let r0 = wrapped.changes.iter().find(|r| r.y == 0).unwrap();
        let r1 = wrapped.changes.iter().find(|r| r.y == 1).unwrap();
        assert_eq!(r0.tag, highlight::WARN);
        assert_eq!(r1.tag, highlight::WARN);
        assert!(
            r0.cells[6..8]
                .iter()
                .all(|g| g.highlight == highlight::WARN)
        );
        assert!(
            r1.cells[0..5]
                .iter()
                .all(|g| g.highlight == highlight::WARN)
        );

        let mut split_word = Screen::new(Size(8, 6), None);
        split_word.feed(b" warning");
        assert_eq!(split_word.snapshot().changes[0].tag, highlight::WARN);
        split_word.feed(b"sample");
        let after = split_word.snapshot();
        let s0 = after.changes.iter().find(|r| r.y == 0).unwrap();
        let s1 = after.changes.iter().find(|r| r.y == 1).unwrap();
        assert_eq!(s0.tag, highlight::NONE);
        assert_eq!(s1.tag, highlight::NONE);
        assert!(s0.cells.iter().all(|g| g.highlight == highlight::NONE));

        let mut hidden = Screen::new(Size(20, 4), None);
        hidden.feed(b"ER\x1b[8mX\x1b[28mROR\r\n");
        let hframe = hidden.snapshot();
        assert_eq!(hframe.changes[0].tag, highlight::NONE);
        assert!(
            hframe.changes[0]
                .cells
                .iter()
                .all(|g| g.highlight == highlight::NONE)
        );

        // Long wrapped logical lines (>16 rows) must not split keywords or cause false matches.
        let mut long_false = Screen::new(Size(8, 20), None);
        long_false.feed(format!("{}warningsample", " ".repeat(129)).as_bytes());
        let lf = long_false.snapshot();
        assert!(lf.changes.iter().all(|r| r.tag == highlight::NONE));
        assert!(
            lf.changes
                .iter()
                .flat_map(|r| &r.cells)
                .all(|g| g.highlight == highlight::NONE)
        );

        let mut long_match = Screen::new(Size(8, 20), None);
        long_match.feed(format!("{}CAUTION", " ".repeat(134)).as_bytes());
        let lm = long_match.snapshot();
        let r16 = lm.changes.iter().find(|r| r.y == 16).unwrap();
        let r17 = lm.changes.iter().find(|r| r.y == 17).unwrap();
        assert_eq!(r16.tag, highlight::WARN);
        assert_eq!(r17.tag, highlight::WARN);
        assert!(
            r16.cells[6..8]
                .iter()
                .all(|g| g.highlight == highlight::WARN)
        );
        assert!(
            r17.cells[0..5]
                .iter()
                .all(|g| g.highlight == highlight::WARN)
        );

        // Breaking a WRAPLINE clears stale highlight on detached continuation rows.
        let mut unwrap = Screen::new(Size(8, 4), None);
        unwrap.feed(b"12345 CAUTION\x1b[1;8H");
        let before = unwrap.snapshot();
        assert_eq!(
            before.changes.iter().find(|r| r.y == 1).unwrap().tag,
            highlight::WARN
        );
        unwrap.feed(b"X");
        let after_unwrap = unwrap.snapshot();
        let u1 = after_unwrap.changes.iter().find(|r| r.y == 1).unwrap();
        assert_eq!(u1.tag, highlight::NONE);
        assert!(u1.cells.iter().all(|g| g.highlight == highlight::NONE));

        // Scrolled viewport re-evaluates visible bottom row when off-screen wrap continuation arrives.
        let mut scrolled = Screen::new(Size(8, 3), None);
        scrolled.feed(b"1\r\n2\r\n12345 CAU");
        scrolled.scroll(1);
        let s_before = scrolled.snapshot();
        assert_eq!(
            s_before.changes.iter().find(|r| r.y == 2).unwrap().tag,
            highlight::NONE
        );
        scrolled.feed(b"TION");
        let s_after = scrolled.snapshot();
        let s_bot = s_after.changes.iter().find(|r| r.y == 2).unwrap();
        assert_eq!(s_bot.tag, highlight::WARN);
        assert!(
            s_bot.cells[6..8]
                .iter()
                .all(|g| g.highlight == highlight::WARN)
        );

        // Repeated symbol keyword stays consistent across scroll offsets.
        let mut dots = Screen::new(Size(8, 3), None);
        dots.set_highlight(HighlightRules::new(true, "...", "", ""));
        dots.feed(format!("{}\r\n\r\n", ".".repeat(89)).as_bytes());
        let d0 = dots.snapshot();
        let last_dot_before = d0.changes.iter().find(|r| r.y == 0).unwrap().cells[0].highlight;
        dots.scroll(1);
        let d1 = dots.snapshot();
        let last_dot_after = d1.changes.iter().find(|r| r.y == 1).unwrap().cells[0].highlight;
        assert_eq!(last_dot_before, last_dot_after);
    }

    #[test]
    fn ai_recent_output_scans_backwards_respects_lines_bytes_and_wraps() {
        let mut screen = Screen::new(Size(10, 4), None);
        // Feed 12 logical lines, including a wrapped line (>10 cols).
        for i in 1..=10 {
            screen.feed(format!("line-{i:02}\r\n").as_bytes());
        }
        screen.feed(b"wrapped-abcdef123456\r\n");
        screen.feed(b"tail-final");

        // Request last 3 logical lines -> returns line-10, wrapped line joined, tail-final; truncated=true.
        let out = screen.ai_recent_output(3);
        assert!(out.truncated);
        assert_eq!(out.lines, 3);
        assert_eq!(out.text, "line-10\nwrapped-abcdef123456\ntail-final");

        // Request more lines than exist -> returns all 12 logical lines; truncated=false.
        let all = screen.ai_recent_output(50);
        assert!(!all.truncated);
        assert_eq!(all.lines, 12);
        assert!(all.text.starts_with("line-01\n"));
        assert!(all.text.ends_with("\ntail-final"));

        // Large payload exceeding 64 KiB (400 lines * 200B = 80 KiB, well under 500-line cap)
        // must hit the 64 KiB byte cap rather than the line cap.
        let mut big = Screen::new(Size(220, 4), None);
        let chunk = format!("{}\r\n", "A".repeat(200));
        for _ in 0..400 {
            big.feed(chunk.as_bytes());
        }
        let capped = big.ai_recent_output(500);
        assert!(capped.truncated);
        assert!(capped.lines < 400);
        assert!(capped.text.len() <= crate::ai::MAX_BYTES);
    }

    #[test]
    fn selected_text_spans_scrollback_and_reverse_order() {
        let mut screen = Screen::new(Size(16, 4), None);
        for i in 1..=12 {
            screen.feed(format!("row-{i:02}\r\n").as_bytes());
        }
        screen.feed(b"tail-line");
        // Grid has 13 lines: bottommost is line 3 ("tail-line"), topmost is line -9 ("row-01").
        screen.scroll(6);
        let forward = screen.selected_text(-9, 0, -7, 5);
        assert_eq!(forward, "row-01\nrow-02\nrow-03");
        let reversed = screen.selected_text(-7, 5, -9, 0);
        assert_eq!(reversed, forward);
        // Span from scrollback into visible viewport bottom.
        let across = screen.selected_text(-1, 0, 3, 8);
        assert_eq!(across, "row-09\nrow-10\nrow-11\nrow-12\ntail-line");

        // Bounded extraction stops early on both line and byte limits.
        let line_capped = screen.selected_text_limited(-9, 0, 3, 8, 3, 1024);
        assert_eq!(line_capped, "row-01\nrow-02\nrow-03");
        let byte_capped = screen.selected_text_limited(-9, 0, 3, 8, 100, 10);
        assert!(byte_capped.len() <= 10);
        assert!(byte_capped.starts_with("row-01"));
    }

    #[test]
    fn audit3_o2_h2_o2_m5_zerowidth_osc_cap_and_sync_flush() {
        let mut screen = Screen::new(Size(40, 6), None);
        // O2-H2: Excessive combining marks per cell are capped to MAX_CELL_ZEROWIDTH.
        let mut combining = String::from("a");
        for _ in 0..500 {
            combining.push('\u{0301}');
        }
        combining.push('Z');
        screen.feed(combining.as_bytes());
        let frame = screen.snapshot();
        let row0 = &frame.changes[0];
        assert!(row0.text.contains('a') && row0.text.contains('Z'));
        let cell_a = &screen.term.grid()[Line(0)][Column(0)];
        assert!(cell_a.zerowidth().map_or(0, |z| z.len()) <= MAX_CELL_ZEROWIDTH);

        // O2-H2: Oversized OSC payload is aborted cleanly and subsequent text still renders.
        let mut huge_osc = b"\x1b]0;".to_vec();
        huge_osc.resize(MAX_OSC_BYTES + 8192, b'X');
        huge_osc.push(0x07);
        huge_osc.extend_from_slice(b"\r\nAFTER_OSC");
        screen.feed(&huge_osc);
        let frame = screen.snapshot();
        assert!(frame.changes.iter().any(|r| r.text.contains("AFTER_OSC")));

        // O2-M5: DEC 2026 synchronized output exposes deadline and flushes cleanly on flush_sync().
        screen.feed(b"\x1b[?2026h\r\nSYNC_TEXT");
        assert!(screen.sync_deadline().is_some());
        assert!(screen.flush_sync());
        assert!(screen.sync_deadline().is_none());
        let frame = screen.snapshot();
        assert!(frame.changes.iter().any(|r| r.text.contains("SYNC_TEXT")));

        // ASCII fast-path still caps combining marks when DEC 2026 sync closes via ASCII sequence,
        // and shrinks oversized reusable OSC buffers back below MAX_OSC_BUFFER_BYTES.
        let mut sync_comb = String::from("\x1b[?2026h\r\nb");
        for _ in 0..200 {
            sync_comb.push('\u{0301}');
        }
        screen.feed(sync_comb.as_bytes());
        assert!(screen.sync_deadline().is_some());
        screen.feed(b"\x1b[?2026l");
        assert!(screen.sync_deadline().is_none());
        let grid = screen.term.grid();
        for y in 0..screen.term.screen_lines() {
            for x in 0..screen.term.columns() {
                let c = &grid[Line(y as i32)][Column(x)];
                assert!(c.zerowidth().map_or(0, |z| z.len()) <= MAX_CELL_ZEROWIDTH);
            }
        }
        let mut huge_osc2 = b"\x1b]0;".to_vec();
        huge_osc2.resize(MAX_OSC_BUFFER_BYTES + 4096, b'Y');
        huge_osc2.push(0x07);
        screen.feed(&huge_osc2);
        assert!(screen.osc_buf.capacity() <= MAX_OSC_BUFFER_BYTES);
    }
}
