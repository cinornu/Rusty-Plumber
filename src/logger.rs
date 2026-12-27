use crate::ffi::{LogStatus, Token};
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Component, Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub const MIB: usize = 1024 * 1024;
pub const MIN_BUFFER_MIB: u32 = 1;
pub const MAX_BUFFER_MIB: u32 = 32;
pub const DEFAULT_BUFFER_MIB: u32 = 1;
pub const DEFAULT_FLUSH_SECS: u32 = 10;
pub const MIN_FLUSH_SECS: u32 = 5;
pub const MAX_FLUSH_SECS: u32 = 600;
const MAX_DIR_BYTES: usize = 1024;
const MAX_QUEUE_MIB: usize = 64;
const MIN_QUEUE_MIB: usize = 4;
const FLUSH_WAIT_MS: u64 = 1500;

pub fn valid_log_dir(raw: &str) -> bool {
    raw.len() <= MAX_DIR_BYTES && !raw.bytes().any(|b| b == 0 || b == b'\n' || b == b'\r')
}

pub fn valid_buffer_mib(mib: u32) -> bool {
    (MIN_BUFFER_MIB..=MAX_BUFFER_MIB).contains(&mib)
}

pub fn valid_flush_secs(secs: u32) -> bool {
    secs == 0 || (MIN_FLUSH_SECS..=MAX_FLUSH_SECS).contains(&secs)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogConfig {
    pub enabled: bool,
    pub dir: PathBuf,
    pub buffer_bytes: usize,
    pub flush_secs: u32,
    pub max_queue_bytes: usize,
}

impl LogConfig {
    pub fn from_settings(
        root: &Path,
        enabled: bool,
        dir: &str,
        buffer_mib: u32,
        flush_secs: u32,
    ) -> Self {
        let clamped_mib = buffer_mib.clamp(MIN_BUFFER_MIB, MAX_BUFFER_MIB) as usize;
        let buffer_bytes = clamped_mib * MIB;
        let max_queue_bytes =
            (buffer_bytes.saturating_mul(2)).clamp(MIN_QUEUE_MIB * MIB, MAX_QUEUE_MIB * MIB);
        let flush_secs = if flush_secs == 0 {
            0
        } else {
            flush_secs.clamp(MIN_FLUSH_SECS, MAX_FLUSH_SECS)
        };
        let target_dir = if dir.trim().is_empty() || !valid_log_dir(dir) {
            crate::paths::logs_dir(root)
        } else {
            PathBuf::from(dir.trim())
        };
        Self {
            enabled,
            dir: target_dir,
            buffer_bytes,
            flush_secs,
            max_queue_bytes,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EscState {
    Normal,
    Esc,
    Csi,
    Osc,
    OscEsc,
    StString,
    StEsc,
    Charset,
}

const MAX_STR_SEQ_BYTES: usize = 16 * 1024;
const MAX_CSI_PARAM_BYTES: usize = 64;

struct Sanitizer {
    tail: Vec<u8>,
    esc: EscState,
    hidden: bool,
    csi_params: Vec<u8>,
    csi_overflow: bool,
    str_len: usize,
}

impl Sanitizer {
    fn new() -> Self {
        Self {
            tail: Vec::with_capacity(4),
            esc: EscState::Normal,
            hidden: false,
            csi_params: Vec::with_capacity(16),
            csi_overflow: false,
            str_len: 0,
        }
    }

    fn reset(&mut self) {
        self.tail.clear();
        self.esc = EscState::Normal;
        self.hidden = false;
        self.csi_params.clear();
        self.csi_overflow = false;
        self.str_len = 0;
    }

    fn enter_csi(&mut self) {
        self.esc = EscState::Csi;
        self.csi_params.clear();
        self.csi_overflow = false;
    }

    fn enter_osc(&mut self) {
        self.esc = EscState::Osc;
        self.str_len = 0;
    }

    fn enter_st_string(&mut self) {
        self.esc = EscState::StString;
        self.str_len = 0;
    }

    fn apply_sgr(&mut self) {
        if self.csi_overflow {
            return;
        }
        let Ok(params) = std::str::from_utf8(&self.csi_params) else {
            return;
        };
        if !params
            .bytes()
            .all(|b| b.is_ascii_digit() || b == b';' || b == b':')
        {
            return;
        }
        if params.is_empty() {
            self.hidden = false;
            return;
        }
        let tokens: Vec<&str> = params.split(';').collect();
        let mut i = 0;
        while i < tokens.len() {
            let tok = tokens[i];
            if tok.is_empty() || tok == "0" || tok == "28" {
                self.hidden = false;
            } else if tok == "8" {
                self.hidden = true;
            } else if matches!(tok, "38" | "48" | "58") {
                // Skip extended color arguments so color index 8 or 28 does not toggle SGR 8.
                if let Some(&mode) = tokens.get(i + 1) {
                    if mode == "5" {
                        i += 2;
                    } else if mode == "2" {
                        i += 4;
                    }
                }
            }
            i += 1;
        }
    }

    fn handle_esc_dispatch(&mut self, ch: char) {
        match ch {
            '[' => self.enter_csi(),
            ']' => self.enter_osc(),
            'P' | '_' | '^' | 'X' => self.enter_st_string(),
            '(' | ')' | '*' | '+' => self.esc = EscState::Charset,
            'c' => {
                self.hidden = false;
                self.esc = EscState::Normal;
            }
            '\x1b' => self.esc = EscState::Esc,
            _ => self.esc = EscState::Normal,
        }
    }

    fn push(&mut self, input: &[u8], out: &mut Vec<u8>) {
        if input.is_empty() {
            return;
        }
        let mut combined;
        let bytes: &[u8] = if self.tail.is_empty() {
            input
        } else {
            combined = Vec::with_capacity(self.tail.len() + input.len());
            combined.extend_from_slice(&self.tail);
            combined.extend_from_slice(input);
            self.tail.clear();
            &combined
        };
        let mut rest = bytes;
        while !rest.is_empty() {
            match std::str::from_utf8(rest) {
                Ok(valid) => {
                    self.filter_str(valid, out);
                    break;
                }
                Err(err) => {
                    let valid_up_to = err.valid_up_to();
                    if valid_up_to > 0 {
                        self.filter_str(std::str::from_utf8(&rest[..valid_up_to]).unwrap(), out);
                    }
                    if let Some(invalid_len) = err.error_len() {
                        let byte = rest[valid_up_to];
                        if invalid_len == 1 && (0x80..=0x9F).contains(&byte) {
                            match self.esc {
                                EscState::Normal => match byte {
                                    0x9B => self.enter_csi(),
                                    0x9D => self.enter_osc(),
                                    0x90 | 0x98 | 0x9E | 0x9F => self.enter_st_string(),
                                    _ => {}
                                },
                                EscState::Osc | EscState::StString if byte == 0x9C => {
                                    self.esc = EscState::Normal;
                                }
                                _ => {}
                            }
                        } else if self.esc == EscState::Normal {
                            if self.hidden {
                                out.push(b' ');
                            } else {
                                out.extend_from_slice("\u{FFFD}".as_bytes());
                            }
                        }
                        rest = &rest[valid_up_to + invalid_len..];
                    } else {
                        self.tail.extend_from_slice(&rest[valid_up_to..]);
                        break;
                    }
                }
            }
        }
    }

    fn flush_tail(&mut self, out: &mut Vec<u8>) {
        if !self.tail.is_empty() {
            self.tail.clear();
            if self.esc == EscState::Normal {
                if self.hidden {
                    out.push(b' ');
                } else {
                    out.extend_from_slice("\u{FFFD}".as_bytes());
                }
            }
        }
        self.esc = EscState::Normal;
        self.csi_params.clear();
        self.csi_overflow = false;
        self.str_len = 0;
    }

    fn filter_str(&mut self, text: &str, out: &mut Vec<u8>) {
        for ch in text.chars() {
            match self.esc {
                EscState::Normal => match ch {
                    '\x1b' => self.esc = EscState::Esc,
                    '\u{009B}' => self.enter_csi(),
                    '\u{009D}' => self.enter_osc(),
                    '\u{0090}' | '\u{0098}' | '\u{009E}' | '\u{009F}' => self.enter_st_string(),
                    '\r' => {}
                    '\n' | '\t' => out.push(ch as u8),
                    c if (c as u32) < 0x20
                        || c == '\x7f'
                        || ('\u{0080}'..='\u{009F}').contains(&c) => {}
                    c => {
                        if self.hidden {
                            out.push(b' ');
                        } else {
                            let mut buf = [0u8; 4];
                            out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
                        }
                    }
                },
                EscState::Esc => self.handle_esc_dispatch(ch),
                EscState::Charset => self.esc = EscState::Normal,
                EscState::Csi => match ch {
                    '\x18' | '\x1a' => {
                        self.csi_params.clear();
                        self.csi_overflow = false;
                        self.esc = EscState::Normal;
                    }
                    '\x1b' => {
                        self.csi_params.clear();
                        self.csi_overflow = false;
                        self.esc = EscState::Esc;
                    }
                    '@'..='~' => {
                        if ch == 'm' {
                            self.apply_sgr();
                        }
                        self.csi_params.clear();
                        self.csi_overflow = false;
                        self.esc = EscState::Normal;
                    }
                    c if c.is_ascii() && (0x20..=0x3F).contains(&(c as u8)) => {
                        if self.csi_params.len() < MAX_CSI_PARAM_BYTES {
                            self.csi_params.push(c as u8);
                        } else {
                            self.csi_overflow = true;
                        }
                    }
                    _ => {}
                },
                EscState::Osc => match ch {
                    '\x07' | '\u{009C}' | '\x18' | '\x1a' => self.esc = EscState::Normal,
                    '\x1b' => self.esc = EscState::OscEsc,
                    _ => {
                        self.str_len = self.str_len.saturating_add(ch.len_utf8());
                        if self.str_len > MAX_STR_SEQ_BYTES {
                            self.esc = EscState::Normal;
                        }
                    }
                },
                EscState::OscEsc => match ch {
                    '\\' | '\x18' | '\x1a' => self.esc = EscState::Normal,
                    '\x1b' => {}
                    other => self.handle_esc_dispatch(other),
                },
                EscState::StString => match ch {
                    '\u{009C}' | '\x18' | '\x1a' => self.esc = EscState::Normal,
                    '\x1b' => self.esc = EscState::StEsc,
                    _ => {
                        self.str_len = self.str_len.saturating_add(ch.len_utf8());
                        if self.str_len > MAX_STR_SEQ_BYTES {
                            self.esc = EscState::Normal;
                        }
                    }
                },
                EscState::StEsc => match ch {
                    '\\' | '\x18' | '\x1a' => self.esc = EscState::Normal,
                    '\x1b' => {}
                    other => self.handle_esc_dispatch(other),
                },
            }
        }
    }
}

pub fn sanitize_host_for_filename(host: &str) -> String {
    let mut safe: String = host
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    while safe.starts_with('.') || safe.starts_with('_') {
        safe.remove(0);
    }
    while safe.ends_with('.') || safe.ends_with(' ') {
        safe.pop();
    }
    if safe.is_empty() {
        safe = "session".into();
    }
    if safe.len() > 64 {
        safe.truncate(64);
    }
    let upper = safe.to_ascii_uppercase();
    let stem = upper.split('.').next().unwrap_or("");
    let reserved = matches!(
        stem,
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    );
    if reserved { format!("_{safe}") } else { safe }
}

fn log_filename(host: &str, port: u16, id: Token) -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let mut rnd = [0u8; 4];
    let _ = getrandom::fill(&mut rnd);
    let nonce = u32::from_be_bytes(rnd);
    let safe_host = sanitize_host_for_filename(host);
    format!(
        "{secs}_{safe_host}_{port}_s{}_a{}_p{}_{nonce:08x}.log",
        id.session,
        id.attempt,
        std::process::id()
    )
}

fn check_ancestors_no_symlink(dir: &Path) -> std::io::Result<()> {
    let mut current = PathBuf::new();
    for comp in dir.components() {
        match comp {
            Component::Prefix(p) => current.push(p.as_os_str()),
            Component::RootDir => current.push(comp.as_os_str()),
            Component::CurDir => {
                if current.as_os_str().is_empty() {
                    current.push(".");
                }
            }
            Component::ParentDir => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "Parent traversal in log path rejected",
                ));
            }
            Component::Normal(part) => {
                current.push(part);
                match fs::symlink_metadata(&current) {
                    Ok(meta) if meta.file_type().is_symlink() => {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidInput,
                            "Symlink in log path rejected",
                        ));
                    }
                    Ok(meta) if !meta.is_dir() => {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidInput,
                            "Log directory component is not a directory",
                        ));
                    }
                    Ok(_) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e),
                }
            }
        }
    }
    Ok(())
}

enum LogCmd {
    Write(Vec<u8>),
    Flush(mpsc::Sender<bool>),
    Close,
}

struct SharedMetrics {
    written: AtomicU64,
    queued: AtomicU64,
    dropped: AtomicU64,
    current_gen: AtomicU64,
    failed_gen: AtomicU64,
    detail: Mutex<String>,
    path_state: Mutex<(u64, String)>,
}

impl SharedMetrics {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            written: AtomicU64::new(0),
            queued: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
            current_gen: AtomicU64::new(1),
            failed_gen: AtomicU64::new(0),
            detail: Mutex::new(String::new()),
            path_state: Mutex::new((1, String::new())),
        })
    }

    fn current_generation(&self) -> u64 {
        self.current_gen.load(Ordering::Acquire)
    }

    fn is_failed(&self) -> bool {
        self.failed_gen.load(Ordering::Acquire) == self.current_gen.load(Ordering::Acquire)
    }

    fn advance_generation(&self) -> u64 {
        let mut st = self.path_state.lock().unwrap();
        let mut d = self.detail.lock().unwrap();
        let next = st.0.wrapping_add(1).max(1);
        st.0 = next;
        st.1.clear();
        d.clear();
        self.current_gen.store(next, Ordering::Release);
        next
    }

    fn set_error(&self, msg: &str) {
        let st = self.path_state.lock().unwrap();
        let generation = st.0;
        self.failed_gen.store(generation, Ordering::Release);
        let mut d = self.detail.lock().unwrap();
        if d.is_empty() {
            *d = msg.to_owned();
        }
    }

    fn set_error_for_gen(&self, generation: u64, msg: &str) {
        let st = self.path_state.lock().unwrap();
        if st.0 != generation {
            return;
        }
        self.failed_gen.store(generation, Ordering::Release);
        let mut d = self.detail.lock().unwrap();
        if d.is_empty() {
            *d = msg.to_owned();
        }
    }
}

struct PendingAck {
    metrics: Arc<SharedMetrics>,
    generation: u64,
    rx: mpsc::Receiver<bool>,
}

pub struct FlushWait {
    acks: Vec<PendingAck>,
    metrics: Vec<Arc<SharedMetrics>>,
    immediate_ok: bool,
}

impl FlushWait {
    fn new(metrics: Arc<SharedMetrics>, acks: Vec<PendingAck>, immediate_ok: bool) -> Self {
        Self {
            acks,
            metrics: vec![metrics],
            immediate_ok,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.acks.is_empty()
    }

    pub fn merge(&mut self, other: FlushWait) {
        self.acks.extend(other.acks);
        for m in other.metrics {
            if !self.metrics.iter().any(|cur| Arc::ptr_eq(cur, &m)) {
                self.metrics.push(m);
            }
        }
        self.immediate_ok &= other.immediate_ok;
    }

    pub fn wait(self) -> bool {
        self.wait_timeout(Duration::from_millis(FLUSH_WAIT_MS))
    }

    pub fn wait_timeout(self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut all_ok = self.immediate_ok;
        for ack in self.acks {
            let rem = deadline.saturating_duration_since(Instant::now());
            let is_current = ack.generation == ack.metrics.current_generation();
            match ack.rx.recv_timeout(rem) {
                Ok(true) => {}
                Ok(false) => {
                    if is_current {
                        all_ok = false;
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    ack.metrics.set_error_for_gen(
                        ack.generation,
                        "Previous log writer exited unexpectedly; recent output may be incomplete.",
                    );
                    if is_current {
                        all_ok = false;
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    ack.metrics.set_error_for_gen(
                        ack.generation,
                        "Log flush timed out on slow storage; recent output may be incomplete.",
                    );
                    all_ok = false;
                }
            }
        }
        all_ok && self.metrics.iter().all(|m| !m.is_failed())
    }
}

pub struct SessionLogger {
    config: LogConfig,
    host: String,
    port: u16,
    id: Token,
    paused: bool,
    closed: bool,
    sanitizer: Sanitizer,
    buffer: Vec<u8>,
    last_flush: Instant,
    metrics: Arc<SharedMetrics>,
    worker: Option<mpsc::SyncSender<LogCmd>>,
    detached_rxs: Vec<(u64, mpsc::Receiver<bool>)>,
    detached_ok: bool,
}

impl SessionLogger {
    pub fn new(config: LogConfig, host: String, port: u16, id: Token) -> Self {
        Self {
            config,
            host,
            port,
            id,
            paused: false,
            closed: false,
            sanitizer: Sanitizer::new(),
            buffer: Vec::new(),
            last_flush: Instant::now(),
            metrics: SharedMetrics::new(),
            worker: None,
            detached_rxs: Vec::new(),
            detached_ok: true,
        }
    }

    pub fn is_closed(&self) -> bool {
        self.closed
    }

    pub fn update_config(&mut self, next: LogConfig) {
        let was_enabled = self.config.enabled;
        let disabling = was_enabled && !next.enabled;
        let enabling = !was_enabled && next.enabled;
        let dir_changed = self.config.dir != next.dir;
        if disabling || dir_changed {
            // Flush pending bytes using the previous config/path before switching.
            // Preserve sanitizer state when staying active across a folder change so split
            // UTF-8 bytes and in-progress OSC/CSI/DCS/APC sequences remain intact.
            if was_enabled && !self.paused {
                if disabling {
                    self.sanitizer.flush_tail(&mut self.buffer);
                }
                self.dispatch_buffer();
            }
            self.detach_worker();
        } else if was_enabled
            && next.enabled
            && !self.paused
            && !self.closed
            && self.buffer.len() >= next.buffer_bytes
        {
            // Flush existing buffer under the previous queue limit before shrinking limits.
            self.dispatch_buffer();
        }
        self.config = next;
        if enabling {
            self.sanitizer.reset();
            self.last_flush = Instant::now();
            self.metrics.advance_generation();
            self.detached_ok = true;
        } else if dir_changed {
            self.metrics.advance_generation();
            self.detached_ok = true;
        }
    }

    pub fn set_paused(&mut self, paused: bool) {
        if self.paused == paused {
            return;
        }
        if paused {
            self.sanitizer.flush_tail(&mut self.buffer);
            self.dispatch_buffer();
            self.sanitizer.reset();
        } else {
            self.sanitizer.reset();
            self.last_flush = Instant::now();
            if self.metrics.is_failed() {
                self.detach_worker();
                self.metrics.advance_generation();
                self.detached_ok = true;
            }
        }
        self.paused = paused;
    }

    pub fn push(&mut self, data: &[u8]) {
        if !self.config.enabled || self.paused || self.host.is_empty() {
            return;
        }
        if self.closed || self.metrics.is_failed() {
            self.metrics
                .dropped
                .fetch_add(data.len() as u64, Ordering::Relaxed);
            return;
        }
        self.sanitizer.push(data, &mut self.buffer);
        if self.buffer.len() >= self.config.buffer_bytes {
            self.dispatch_buffer();
        } else if self.config.flush_secs > 0
            && !self.buffer.is_empty()
            && self.last_flush.elapsed() >= Duration::from_secs(self.config.flush_secs as u64)
        {
            self.dispatch_buffer();
        }
    }

    fn drain_detached_acks(&mut self) -> Vec<PendingAck> {
        let metrics = self.metrics.clone();
        self.detached_rxs
            .drain(..)
            .map(|(generation, rx)| PendingAck {
                metrics: metrics.clone(),
                generation,
                rx,
            })
            .collect()
    }

    pub fn begin_flush(&mut self, force: bool) -> FlushWait {
        self.prune_detached();
        if self.closed {
            if force {
                let acks = self.drain_detached_acks();
                let ok = self.detached_ok && !self.metrics.is_failed();
                return FlushWait::new(self.metrics.clone(), acks, ok);
            }
            return FlushWait::new(
                self.metrics.clone(),
                Vec::new(),
                self.detached_ok && !self.metrics.is_failed(),
            );
        }
        if self.config.enabled && !self.paused {
            let due = force
                || (!self.buffer.is_empty()
                    && self.config.flush_secs > 0
                    && self.last_flush.elapsed()
                        >= Duration::from_secs(self.config.flush_secs as u64));
            if due {
                // Keep partial UTF-8/ANSI sanitizer state intact on active-stream flush (O2-M10).
                self.dispatch_buffer();
            }
        }
        if !force {
            return FlushWait::new(
                self.metrics.clone(),
                Vec::new(),
                self.detached_ok && !self.metrics.is_failed(),
            );
        }
        let mut acks = self.drain_detached_acks();
        let mut ok = self.detached_ok;
        if let Some(tx) = self.worker.as_ref() {
            let generation = self.metrics.current_generation();
            let (ack_tx, ack_rx) = mpsc::channel();
            match tx.try_send(LogCmd::Flush(ack_tx)) {
                Ok(()) => acks.push(PendingAck {
                    metrics: self.metrics.clone(),
                    generation,
                    rx: ack_rx,
                }),
                Err(_) => {
                    self.metrics.set_error_for_gen(
                        generation,
                        "Log writer busy during flush; recent output may be incomplete.",
                    );
                    ok = false;
                }
            }
        }
        FlushWait::new(self.metrics.clone(), acks, ok)
    }

    pub fn finish(&mut self) {
        if self.closed {
            return;
        }
        self.closed = true;
        if self.config.enabled && !self.paused {
            self.sanitizer.flush_tail(&mut self.buffer);
            self.dispatch_buffer();
        }
        self.detach_worker();
    }

    pub fn begin_finish(&mut self) -> FlushWait {
        self.finish();
        self.prune_detached();
        let acks = self.drain_detached_acks();
        FlushWait::new(
            self.metrics.clone(),
            acks,
            self.detached_ok && !self.metrics.is_failed(),
        )
    }

    pub fn status(&self) -> LogStatus {
        let failed = self.metrics.is_failed();
        LogStatus {
            active: self.config.enabled && !self.paused && !self.closed && !failed,
            paused: self.config.enabled && self.paused,
            failed,
            written_bytes: self.metrics.written.load(Ordering::Relaxed),
            buffered_bytes: self.buffer.len() as u64 + self.metrics.queued.load(Ordering::Acquire),
            dropped_bytes: self.metrics.dropped.load(Ordering::Relaxed),
            path: self.metrics.path_state.lock().unwrap().1.clone(),
            detail: self.metrics.detail.lock().unwrap().clone(),
        }
    }

    fn dispatch_buffer(&mut self) {
        if self.buffer.is_empty() {
            return;
        }
        self.last_flush = Instant::now();
        let chunk = std::mem::take(&mut self.buffer);
        let len = chunk.len() as u64;
        if self.metrics.is_failed() {
            self.metrics.dropped.fetch_add(len, Ordering::Relaxed);
            return;
        }
        let queued = self.metrics.queued.load(Ordering::Acquire);
        if queued.saturating_add(len) > self.config.max_queue_bytes as u64 {
            self.metrics.dropped.fetch_add(len, Ordering::Relaxed);
            self.metrics
                .set_error("Log queue limit reached; some output was dropped.");
            return;
        }
        self.ensure_worker();
        let Some(tx) = self.worker.as_ref() else {
            self.metrics.dropped.fetch_add(len, Ordering::Relaxed);
            self.metrics.set_error("Could not start log writer.");
            return;
        };
        self.metrics.queued.fetch_add(len, Ordering::AcqRel);
        if tx.try_send(LogCmd::Write(chunk)).is_err() {
            self.metrics.queued.fetch_sub(len, Ordering::AcqRel);
            self.metrics.dropped.fetch_add(len, Ordering::Relaxed);
            self.metrics
                .set_error("Log writer busy or closed; some output was dropped.");
        }
    }

    fn prune_detached(&mut self) {
        let cur_gen = self.metrics.current_generation();
        let mut keep = Vec::with_capacity(self.detached_rxs.len());
        for (generation, rx) in self.detached_rxs.drain(..) {
            match rx.try_recv() {
                Ok(true) => {}
                Ok(false) => {
                    if generation == cur_gen {
                        self.detached_ok = false;
                    }
                }
                Err(mpsc::TryRecvError::Empty) => keep.push((generation, rx)),
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.metrics.set_error_for_gen(
                        generation,
                        "Previous log writer exited unexpectedly; recent output may be incomplete.",
                    );
                    if generation == cur_gen {
                        self.detached_ok = false;
                    }
                }
            }
        }
        self.detached_rxs = keep;
    }

    fn detach_worker(&mut self) {
        self.prune_detached();
        if let Some(tx) = self.worker.take() {
            let generation = self.metrics.current_generation();
            let (ack_tx, ack_rx) = mpsc::channel();
            match tx.try_send(LogCmd::Flush(ack_tx)) {
                Ok(()) => self.detached_rxs.push((generation, ack_rx)),
                Err(_) => {
                    self.metrics.set_error_for_gen(
                        generation,
                        "Log writer busy during flush; recent output may be incomplete.",
                    );
                    self.detached_ok = false;
                }
            }
            let _ = tx.try_send(LogCmd::Close);
            // Dropping `tx` also terminates the worker after draining queued Write commands
            // without blocking UI or shared Tokio threads.
        }
    }

    fn ensure_worker(&mut self) {
        if self.worker.is_some() {
            return;
        }
        let (tx, rx) = mpsc::sync_channel::<LogCmd>(32);
        let dir = self.config.dir.clone();
        let host = self.host.clone();
        let port = self.port;
        let id = self.id;
        let metrics = self.metrics.clone();
        let generation = self.metrics.current_generation();
        if thread::Builder::new()
            .name(format!("rp-log-s{}", id.session))
            .spawn(move || run_worker(rx, dir, host, port, id, metrics, generation))
            .is_ok()
        {
            self.worker = Some(tx);
        }
    }
}

impl Drop for SessionLogger {
    fn drop(&mut self) {
        self.finish();
    }
}

fn open_log_file(dir: &Path, host: &str, port: u16, id: Token) -> std::io::Result<(File, PathBuf)> {
    check_ancestors_no_symlink(dir)?;
    fs::create_dir_all(dir)?;
    check_ancestors_no_symlink(dir)?;
    for _ in 0..4 {
        let path = dir.join(log_filename(host, port, id));
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        match opts.open(&path) {
            Ok(file) => return Ok((file, path)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "Could not create unique log file",
    ))
}

fn write_chunk_tracked<W: Write>(
    writer: &mut W,
    chunk: &[u8],
    metrics: &SharedMetrics,
) -> std::io::Result<()> {
    let mut done = 0usize;
    while done < chunk.len() {
        match writer.write(&chunk[done..]) {
            Ok(0) => {
                let rem = (chunk.len() - done) as u64;
                metrics.queued.fetch_sub(rem, Ordering::AcqRel);
                metrics.dropped.fetch_add(rem, Ordering::Relaxed);
                return Err(std::io::Error::new(
                    std::io::ErrorKind::WriteZero,
                    "Short write to log file",
                ));
            }
            Ok(n) => {
                done += n;
                metrics.written.fetch_add(n as u64, Ordering::Relaxed);
                metrics.queued.fetch_sub(n as u64, Ordering::AcqRel);
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => {
                let rem = (chunk.len() - done) as u64;
                metrics.queued.fetch_sub(rem, Ordering::AcqRel);
                metrics.dropped.fetch_add(rem, Ordering::Relaxed);
                return Err(e);
            }
        }
    }
    Ok(())
}

fn run_worker(
    rx: mpsc::Receiver<LogCmd>,
    dir: PathBuf,
    host: String,
    port: u16,
    id: Token,
    metrics: Arc<SharedMetrics>,
    generation: u64,
) {
    let mut file: Option<File> = None;
    let mut broken = false;
    while let Ok(cmd) = rx.recv() {
        match cmd {
            LogCmd::Write(chunk) => {
                let len = chunk.len() as u64;
                if broken {
                    metrics.queued.fetch_sub(len, Ordering::AcqRel);
                    metrics.dropped.fetch_add(len, Ordering::Relaxed);
                    continue;
                }
                if file.is_none() {
                    match open_log_file(&dir, &host, port, id) {
                        Ok((opened, path)) => {
                            let mut st = metrics.path_state.lock().unwrap();
                            if st.0 == generation {
                                st.1 = path.to_string_lossy().into_owned();
                            }
                            file = Some(opened);
                        }
                        Err(_) => {
                            broken = true;
                            metrics.queued.fetch_sub(len, Ordering::AcqRel);
                            metrics.dropped.fetch_add(len, Ordering::Relaxed);
                            metrics.set_error_for_gen(
                                generation,
                                "Log write failed. Check folder permissions and space.",
                            );
                            continue;
                        }
                    }
                }
                if let Some(f) = file.as_mut() {
                    if write_chunk_tracked(f, &chunk, &metrics).is_err() {
                        broken = true;
                        file = None;
                        metrics.set_error_for_gen(
                            generation,
                            "Log write failed. Disk may be full or unavailable.",
                        );
                    }
                }
            }
            LogCmd::Flush(ack) => {
                let mut ok = !broken;
                if let Some(f) = file.as_mut() {
                    if f.flush().is_err() {
                        broken = true;
                        file = None;
                        ok = false;
                        metrics
                            .set_error_for_gen(generation, "Log flush failed. Check disk space.");
                    }
                }
                let _ = ack.send(ok);
            }
            LogCmd::Close => {
                if let Some(f) = file.as_mut() {
                    let _ = f.flush();
                }
                break;
            }
        }
    }
    if let Some(f) = file.as_mut() {
        let _ = f.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token(session: u64, attempt: u64) -> Token {
        Token { session, attempt }
    }

    #[test]
    fn disabled_logger_writes_nothing_and_leaves_no_files() {
        let dir = tempfile::tempdir().unwrap();
        let logs = dir.path().join("logs");
        let cfg = LogConfig::from_settings(dir.path(), false, "", 1, 10);
        let mut logger = SessionLogger::new(cfg, "demo.example".into(), 22, token(1, 1));
        logger.push("SECRET_STRING_NEVER_WRITE\r\n".as_bytes());
        assert!(logger.begin_flush(true).wait());
        logger.finish();
        assert!(!logs.exists());
        let st = logger.status();
        assert!(!st.active && !st.failed && st.written_bytes == 0 && st.buffered_bytes == 0);
    }

    #[test]
    fn utf8_split_and_ansi_strip_preserves_korean_without_loss() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = LogConfig::from_settings(dir.path(), true, "", 1, 10);
        let mut logger = SessionLogger::new(cfg, "server.example".into(), 2222, token(2, 1));
        let korean = "한글 로그 확인\r\n".as_bytes();
        logger.push(b"\x1b[31mERR");
        logger.push(b"\x1b[0m ");
        logger.push(&korean[..2]);
        logger.push(&korean[2..5]);
        logger.push(&korean[5..]);
        logger.push(b"\x1b]0;WindowTitle\x07\x1bPignored-dcs\x1b\\\x1b_ignored-apc\x1b\\OK\r\n");
        assert!(logger.begin_flush(true).wait());
        let st = logger.status();
        assert!(!st.failed && st.dropped_bytes == 0 && !st.path.is_empty());
        let content = fs::read_to_string(&st.path).unwrap();
        assert_eq!(content, "ERR 한글 로그 확인\nOK\n");
        assert_eq!(st.written_bytes, content.len() as u64);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&st.path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[test]
    fn ram_buffer_auto_flushes_at_threshold_without_forced_flush() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = LogConfig::from_settings(dir.path(), true, "", 1, 0);
        cfg.buffer_bytes = 64;
        let mut logger = SessionLogger::new(cfg, "ssd.example".into(), 22, token(3, 1));
        logger.push(b"hello world\n");
        assert!(logger.begin_flush(false).wait());
        let mid = logger.status();
        assert!(mid.active && mid.written_bytes == 0 && mid.buffered_bytes == 12);
        assert!(mid.path.is_empty());

        // Reaching buffer_bytes triggers automatic batch flush without force=true.
        logger.push(&b"x".repeat(60));
        let start = Instant::now();
        while logger.status().written_bytes < 72 && start.elapsed() < Duration::from_secs(2) {
            thread::sleep(Duration::from_millis(10));
        }
        let after = logger.status();
        assert_eq!(after.written_bytes, 72);
        assert_eq!(after.buffered_bytes, 0);
        assert!(!after.path.is_empty());
    }

    #[test]
    fn dir_change_flushes_pending_output_to_previous_dir_first() {
        let dir = tempfile::tempdir().unwrap();
        let dir_a = dir.path().join("logs_a");
        let dir_b = dir.path().join("logs_b");
        let mut cfg_a = LogConfig::from_settings(dir.path(), true, dir_a.to_str().unwrap(), 1, 0);
        cfg_a.buffer_bytes = 1024;
        let mut logger = SessionLogger::new(cfg_a, "move.example".into(), 22, token(6, 1));
        logger.push(b"belongs_to_a\n");
        assert_eq!(logger.status().written_bytes, 0);

        let mut cfg_b = LogConfig::from_settings(dir.path(), true, dir_b.to_str().unwrap(), 1, 0);
        cfg_b.buffer_bytes = 1024;
        logger.update_config(cfg_b);
        logger.push(b"belongs_to_b\n");
        // begin_finish() deterministically waits for both the detached dir_a worker and dir_b worker.
        assert!(logger.begin_finish().wait());

        let a_files: Vec<_> = fs::read_dir(&dir_a)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        let b_files: Vec<_> = fs::read_dir(&dir_b)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        assert_eq!(a_files.len(), 1);
        assert_eq!(b_files.len(), 1);
        assert_eq!(fs::read_to_string(&a_files[0]).unwrap(), "belongs_to_a\n");
        assert_eq!(fs::read_to_string(&b_files[0]).unwrap(), "belongs_to_b\n");
    }

    #[test]
    fn buffer_shrink_flushes_existing_buffer_without_dropping() {
        let dir = tempfile::tempdir().unwrap();
        let large_cfg = LogConfig::from_settings(dir.path(), true, "", 8, 0);
        let mut logger = SessionLogger::new(large_cfg, "shrink.example".into(), 22, token(9, 1));
        let payload = vec![b'A'; 5 * MIB];
        logger.push(&payload);
        assert_eq!(logger.status().written_bytes, 0);
        assert_eq!(logger.status().buffered_bytes, payload.len() as u64);

        // Shrinking buffer_mib from 8 MiB (16 MiB queue) to 1 MiB (4 MiB queue) must flush
        // the existing 5 MiB under the previous queue limit without dropping.
        let small_cfg = LogConfig::from_settings(dir.path(), true, "", 1, 0);
        logger.update_config(small_cfg);
        assert!(logger.begin_finish().wait());
        let st = logger.status();
        assert!(!st.failed && st.dropped_bytes == 0);
        assert_eq!(st.written_bytes, payload.len() as u64);
        assert_eq!(fs::metadata(&st.path).unwrap().len(), payload.len() as u64);
    }

    #[test]
    fn disabling_before_finish_still_waits_for_detached_worker() {
        let dir = tempfile::tempdir().unwrap();
        let cfg_on = LogConfig::from_settings(dir.path(), true, "", 1, 0);
        let mut logger = SessionLogger::new(cfg_on, "off.example".into(), 22, token(10, 1));
        logger.push(b"final line before off\n");
        let cfg_off = LogConfig::from_settings(dir.path(), false, "", 1, 0);
        logger.update_config(cfg_off);
        assert!(logger.begin_finish().wait());
        let st = logger.status();
        assert!(!st.failed && st.dropped_bytes == 0 && !st.path.is_empty());
        assert_eq!(
            fs::read_to_string(&st.path).unwrap(),
            "final line before off\n"
        );
    }

    #[test]
    fn raw_8bit_c1_sequences_are_stripped_without_corrupting_utf8() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = LogConfig::from_settings(dir.path(), true, "", 1, 0);
        let mut logger = SessionLogger::new(cfg, "c1.example".into(), 22, token(11, 1));
        let korean = "가나다".as_bytes();
        logger.push(&korean[..1]);
        logger.push(&korean[1..]);
        // Raw 8-bit CSI (0x9B) + OSC (0x9D ... 0x9C) split across chunks.
        logger.push(b"\x9b31");
        logger.push(b"mOK\x9d0;hidden\x9c!\n");
        assert!(logger.begin_finish().wait());
        assert_eq!(
            fs::read_to_string(logger.status().path).unwrap(),
            "가나다OK!\n"
        );
    }

    #[test]
    fn pause_resets_incomplete_escape_state() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = LogConfig::from_settings(dir.path(), true, "", 1, 0);
        let mut logger = SessionLogger::new(cfg, "esc.example".into(), 22, token(7, 1));
        // Start OSC sequence, pause before BEL terminator, then resume with normal text.
        logger.push(b"before \x1b]0;title");
        logger.set_paused(true);
        logger.push(b"\x07ignored_while_paused");
        logger.set_paused(false);
        logger.push(b"after\n");
        assert!(logger.begin_flush(true).wait());
        assert_eq!(
            fs::read_to_string(logger.status().path).unwrap(),
            "before after\n"
        );
    }

    #[test]
    fn partial_write_tracks_written_and_dropped_accurately() {
        struct ShortWriter(usize);
        impl Write for ShortWriter {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                if self.0 == 0 {
                    return Err(std::io::Error::other("disk full"));
                }
                let n = self.0.min(buf.len());
                self.0 -= n;
                Ok(n)
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let metrics = SharedMetrics::new();
        metrics.queued.store(10, Ordering::Release);
        let mut w = ShortWriter(4);
        assert!(write_chunk_tracked(&mut w, b"0123456789", &metrics).is_err());
        assert_eq!(metrics.written.load(Ordering::Relaxed), 4);
        assert_eq!(metrics.dropped.load(Ordering::Relaxed), 6);
        assert_eq!(metrics.queued.load(Ordering::Acquire), 0);
    }

    #[test]
    fn write_failure_returns_false_and_is_isolated_per_session() {
        let dir = tempfile::tempdir().unwrap();
        let blocker = dir.path().join("not_a_dir");
        fs::write(&blocker, b"file").unwrap();
        let mut bad_cfg =
            LogConfig::from_settings(dir.path(), true, blocker.to_str().unwrap(), 1, 0);
        bad_cfg.buffer_bytes = 8;
        let mut bad = SessionLogger::new(bad_cfg, "a.example".into(), 22, token(4, 1));

        let mut good_cfg = LogConfig::from_settings(dir.path(), true, "", 1, 0);
        good_cfg.buffer_bytes = 8;
        let mut good = SessionLogger::new(good_cfg, "b.example".into(), 22, token(5, 1));

        bad.push(b"0123456789");
        assert!(!bad.begin_flush(true).wait());
        bad.push(b"more output");
        good.push(b"healthy output\n");
        assert!(good.begin_flush(true).wait());

        let bad_st = bad.status();
        let good_st = good.status();
        assert!(bad_st.failed && !bad_st.detail.is_empty() && bad_st.dropped_bytes > 0);
        assert!(!good_st.failed && good_st.dropped_bytes == 0);
        assert_eq!(
            fs::read_to_string(&good_st.path).unwrap(),
            "healthy output\n"
        );
    }

    #[cfg(unix)]
    #[test]
    fn intermediate_symlink_ancestor_is_rejected() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real");
        fs::create_dir_all(&real).unwrap();
        let link = dir.path().join("link");
        symlink(&real, &link).unwrap();
        let nested = link.join("child_logs");
        assert!(open_log_file(&nested, "sym.example", 22, token(8, 1)).is_err());
    }

    #[test]
    fn active_dir_change_preserves_split_utf8_and_osc_state() {
        let dir = tempfile::tempdir().unwrap();
        let dir_a = dir.path().join("a");
        let dir_b = dir.path().join("b");
        let cfg_a = LogConfig::from_settings(dir.path(), true, dir_a.to_str().unwrap(), 1, 0);
        let cfg_b = LogConfig::from_settings(dir.path(), true, dir_b.to_str().unwrap(), 1, 0);
        let mut logger = SessionLogger::new(cfg_a, "utf8dir.example".into(), 22, token(11, 1));
        let korean = "가".as_bytes();
        // Completed prefix + first byte of '가', then switch folder while active.
        logger.push(b"pre ");
        logger.push(&korean[..1]);
        logger.update_config(cfg_b);
        // Complete '가', then start OSC before another switch and finish it in a third folder.
        logger.push(&korean[1..]);
        logger.push(b" \x1b]0;secret_title");
        let dir_c = dir.path().join("c");
        let cfg_c = LogConfig::from_settings(dir.path(), true, dir_c.to_str().unwrap(), 1, 0);
        logger.update_config(cfg_c);
        logger.push(b"_tail\x07after\n");
        logger.finish();
        assert!(logger.begin_flush(true).wait());

        let read_only_file = |d: &Path| {
            let mut files: Vec<_> = fs::read_dir(d)
                .unwrap()
                .filter_map(Result::ok)
                .map(|e| e.path())
                .collect();
            assert_eq!(files.len(), 1);
            fs::read_to_string(files.pop().unwrap()).unwrap()
        };
        assert_eq!(read_only_file(&dir_a), "pre ");
        assert_eq!(read_only_file(&dir_b), "가 ");
        assert_eq!(read_only_file(&dir_c), "after\n");
    }

    #[test]
    fn paused_force_flush_waits_for_active_worker_and_same_dir_reenable_bumps_generation() {
        let dir = tempfile::tempdir().unwrap();
        let cfg_on = LogConfig::from_settings(dir.path(), true, "", 1, 0);
        let cfg_off = LogConfig::from_settings(dir.path(), false, "", 1, 0);
        let mut logger = SessionLogger::new(cfg_on.clone(), "gen.example".into(), 22, token(12, 1));
        logger.push(b"first\n");
        logger.set_paused(true);
        // Force flush while paused must wait for the current worker to finish writing.
        assert!(logger.begin_flush(true).wait());
        let first_path = logger.status().path;
        assert!(!first_path.is_empty());
        assert_eq!(fs::read_to_string(&first_path).unwrap(), "first\n");
        let gen1 = logger.metrics.path_state.lock().unwrap().0;

        // OFF -> ON in the same directory must bump generation when the new worker spawns
        // so an old worker cannot overwrite the new worker's displayed path.
        logger.set_paused(false);
        logger.update_config(cfg_off);
        logger.update_config(cfg_on);
        logger.push(b"second\n");
        assert!(logger.begin_flush(true).wait());
        let gen2 = logger.metrics.path_state.lock().unwrap().0;
        assert_ne!(gen2, gen1);
        let second_path = logger.status().path;
        assert_ne!(second_path, first_path);
        assert_eq!(fs::read_to_string(&second_path).unwrap(), "second\n");
    }

    #[test]
    fn filename_sanitizes_traversal_and_windows_reserved_names() {
        assert_eq!(sanitize_host_for_filename("../etc/passwd"), "etc_passwd");
        assert_eq!(sanitize_host_for_filename("CON"), "_CON");
        assert_eq!(sanitize_host_for_filename("nul.txt"), "_nul.txt");
        assert_eq!(sanitize_host_for_filename("::1"), "1");
        assert_eq!(sanitize_host_for_filename("..."), "session");
    }

    #[test]
    fn audit3_o2_m7_m8_m9_m10_logger_generation_sgr8_osc_recovery_and_active_flush() {
        // O2-M8: SGR 8 (HIDDEN) masks printable characters while 256-color index 8 does not.
        let mut san = Sanitizer::new();
        let mut out = Vec::new();
        san.push(
            b"open \x1b[8msecret\x1b[28m visible \x1b[38;5;8mgray8\x1b[0m \x1b[8mhide\x1b[mok\n",
            &mut out,
        );
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "open        visible gray8     ok\n"
        );

        // O2-M9: CAN/SUB and ESC-[ inside incomplete OSC/DCS recover cleanly to normal output.
        let mut san = Sanitizer::new();
        let mut out = Vec::new();
        san.push(
            b"A\x1b]0;unterminated\x18B\x1bPunterminated\x1b[31mC\n",
            &mut out,
        );
        assert_eq!(String::from_utf8(out).unwrap(), "ABC\n");

        // O2-M10: Active-stream force flush preserves split UTF-8 and in-flight CSI state.
        let dir = tempfile::tempdir().unwrap();
        let cfg = LogConfig::from_settings(dir.path(), true, "", 1, 0);
        let mut logger = SessionLogger::new(cfg, "flush.example".into(), 22, token(20, 1));
        let han = "한글".as_bytes();
        logger.push(&han[..1]);
        assert!(logger.begin_flush(true).wait());
        logger.push(&han[1..]);
        logger.push(b"\x1b[3");
        assert!(logger.begin_flush(true).wait());
        logger.push(b"1mOK\n");
        assert!(logger.begin_finish().wait());
        assert_eq!(
            fs::read_to_string(logger.status().path).unwrap(),
            "한글OK\n"
        );

        // O2-M7: Switching to a writable folder after a write failure clears failed state cleanly.
        let blocker = dir.path().join("not-a-dir");
        fs::write(&blocker, b"x").unwrap();
        let bad_cfg = LogConfig::from_settings(dir.path(), true, blocker.to_str().unwrap(), 1, 0);
        let mut logger = SessionLogger::new(bad_cfg, "recover.example".into(), 22, token(21, 1));
        logger.push(b"fail\n");
        assert!(!logger.begin_flush(true).wait());
        assert!(logger.status().failed);

        let good_dir = dir.path().join("good-logs");
        let good_cfg = LogConfig::from_settings(dir.path(), true, good_dir.to_str().unwrap(), 1, 0);
        logger.update_config(good_cfg);
        assert!(!logger.status().failed);
        logger.push(b"recovered\n");
        assert!(logger.begin_finish().wait());
        assert!(!logger.status().failed);
        assert_eq!(
            fs::read_to_string(logger.status().path).unwrap(),
            "recovered\n"
        );
    }

    #[test]
    fn late_previous_generation_acks_do_not_fail_recovered_flush_or_finish() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = LogConfig::from_settings(dir.path(), true, "", 1, 0);
        let mut logger = SessionLogger::new(cfg, "ack-gen.example".into(), 22, token(22, 1));
        let old_gen = logger.metrics.current_generation();
        logger.metrics.advance_generation();
        let cur_gen = logger.metrics.current_generation();
        assert_ne!(old_gen, cur_gen);

        // 1. Late previous-generation `false` and disconnect during force flush must not fail current gen.
        let (old_false_tx, old_false_rx) = mpsc::channel();
        let (old_drop_tx, old_drop_rx) = mpsc::channel();
        logger.detached_rxs.push((old_gen, old_false_rx));
        logger.detached_rxs.push((old_gen, old_drop_rx));
        logger.push(b"line1\n");
        let flush_wait = logger.begin_flush(true);
        old_false_tx.send(false).unwrap();
        drop(old_drop_tx);
        assert!(flush_wait.wait());
        assert!(!logger.status().failed);

        // 2. Previous-generation timeout returns false (wait incomplete) without poisoning current gen.
        let (_old_hang_tx, old_hang_rx) = mpsc::channel();
        logger.detached_rxs.push((old_gen, old_hang_rx));
        let timeout_wait = logger.begin_flush(true);
        assert!(!timeout_wait.wait_timeout(Duration::from_millis(20)));
        assert!(!logger.status().failed);

        // 3. Late previous-generation `false` arriving after begin_finish() must not fail finish().
        let (old_finish_tx, old_finish_rx) = mpsc::channel();
        logger.detached_rxs.push((old_gen, old_finish_rx));
        logger.push(b"line2\n");
        let finish_wait = logger.begin_finish();
        old_finish_tx.send(false).unwrap();
        assert!(finish_wait.wait());
        assert!(!logger.status().failed);
        assert_eq!(
            fs::read_to_string(logger.status().path).unwrap(),
            "line1\nline2\n"
        );

        // 4. Current-generation `false` still fails finish().
        let cfg2 = LogConfig::from_settings(dir.path(), true, "", 1, 0);
        let mut logger2 = SessionLogger::new(cfg2, "cur-gen.example".into(), 22, token(23, 1));
        let cur_gen2 = logger2.metrics.current_generation();
        let (cur_false_tx, cur_false_rx) = mpsc::channel();
        logger2.detached_rxs.push((cur_gen2, cur_false_rx));
        let wait2 = logger2.begin_finish();
        cur_false_tx.send(false).unwrap();
        assert!(!wait2.wait());
    }
}
