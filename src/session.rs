use crate::{
    ffi::{self, Frame, Modes, Phase, State, Token},
    ssh::Russh,
    terminal::{Screen, Size},
};
use alacritty_terminal::term::TermMode;
use std::{
    cell::Cell,
    future::Future,
    io::Write,
    path::PathBuf,
    sync::{Arc, Mutex},
};
use tokio::{
    runtime::Runtime,
    sync::{mpsc, oneshot, watch},
    task::JoinHandle,
};
use zeroize::Zeroizing;

thread_local! {
    static SCREEN_WAKE: Cell<bool> = const { Cell::new(false) };
}

// The synchronous C++ wake bridge consumes this marker on the sending thread.
pub fn take_screen_wake() -> bool {
    SCREEN_WAKE.replace(false)
}

pub enum LoginMethod {
    Password(Zeroizing<String>),
    PrivateKey {
        key: Zeroizing<String>,
        from_file: bool,
        passphrase: Zeroizing<String>,
    },
}
pub type Credentials = (Zeroizing<String>, LoginMethod, String);
pub type Outcome = Result<(), String>;
pub trait Engine: Send + 'static {
    fn run(self, connection: Connection) -> impl Future<Output = Outcome> + Send;
}
pub struct Connection {
    pub host: String,
    pub port: u16,
    pub keys: PathBuf,
    pub link: Arc<Link>,
    pub input: mpsc::Receiver<Vec<u8>>,
    pub size: watch::Receiver<Size>,
    pub sftp: bool,
}
pub enum Reply {
    Key(oneshot::Sender<bool>),
    Login(oneshot::Sender<Credentials>),
}
struct Progress {
    state: State,
    pending: Option<Reply>,
    peer: Option<std::net::IpAddr>,
    account: Zeroizing<String>,
    fingerprint: String,
    authenticated_fp: String,
    auth_sequence: u64,
}
pub struct Link {
    pub remote: crate::files::Remote,
    pub sftp_enabled: bool,
    dirty: std::sync::atomic::AtomicBool,
    #[cfg(test)]
    pub(crate) changed: tokio::sync::Notify,
    prior: Mutex<Option<(Arc<Link>, String)>>,
    status: Mutex<Progress>,
    pub screen: Mutex<Screen>,
    logger: Mutex<crate::logger::SessionLogger>,
    pending_finish: Mutex<Option<crate::logger::FlushWait>>,
}
impl Link {
    fn new(
        id: Token,
        size: Size,
        tx: Option<mpsc::Sender<Vec<u8>>>,
        log_config: crate::logger::LogConfig,
        host: String,
        port: u16,
        sftp_enabled: bool,
    ) -> Self {
        Self {
            #[cfg(test)]
            changed: Default::default(),
            remote: Default::default(),
            sftp_enabled,
            dirty: Default::default(),
            prior: Default::default(),
            status: Mutex::new(Progress {
                state: State {
                    id,
                    phase: Phase::Idle,
                    reached_shell: false,
                    failed: false,
                    detail: String::new(),
                },
                pending: None,
                peer: None,
                account: Default::default(),
                fingerprint: String::new(),
                authenticated_fp: String::new(),
                auth_sequence: 0,
            }),
            screen: Mutex::new(Screen::new(size, tx)),
            logger: Mutex::new(crate::logger::SessionLogger::new(
                log_config, host, port, id,
            )),
            pending_finish: Mutex::new(None),
        }
    }
    pub fn set_peer(&self, ip: std::net::IpAddr) {
        if self.status.lock().unwrap().peer.replace(ip) != Some(ip) {
            ffi::wake();
        }
    }
    pub fn verified_key(&self, fingerprint: String) {
        self.status.lock().unwrap().fingerprint = fingerprint;
    }
    pub fn fingerprint(&self) -> String {
        self.status.lock().unwrap().fingerprint.clone()
    }
    pub fn authenticated(&self, account: Zeroizing<String>, fingerprint: String) {
        let mut p = self.status.lock().unwrap();
        p.account = account;
        p.authenticated_fp = fingerprint;
    }
    pub fn publish(&self, phase: Phase, detail: String, pending: Option<Reply>) -> bool {
        let mut p = self.status.lock().unwrap();
        if p.state.phase == Phase::Closed {
            return false;
        }
        if phase == Phase::Login {
            p.auth_sequence += 1;
            p.authenticated_fp.clear();
        }
        p.state.phase = phase;
        p.state.reached_shell |= phase == Phase::Online;
        p.state.failed = phase == Phase::Closed
            && !p.state.reached_shell
            && !matches!(
                detail.as_str(),
                "" | "Cancelled / disconnected locally" | "Login cancelled"
            );
        p.state.detail = detail;
        p.pending = pending;
        #[cfg(test)]
        self.changed.notify_one();
        ffi::wake();
        true
    }
    pub fn close(&self, reason: String) {
        let (id, flushed) = {
            // Hold screen lock before logger lock (same lock order as feed()) so any
            // bytes already rendered into screen cannot race past logger.finish().
            let mut screen = self.screen.lock().unwrap();
            let flushed = screen.flush_sync();
            self.logger.lock().unwrap().finish();
            (self.status.lock().unwrap().state.id, flushed)
        };
        if flushed {
            self.dirty.store(true, std::sync::atomic::Ordering::Release);
        }
        crate::ai::notify_session_closed(id);
        self.publish(Phase::Closed, reason, None);
    }
    pub fn flush_sync(&self) {
        if self.screen.lock().unwrap().flush_sync() {
            self.dirty.store(true, std::sync::atomic::Ordering::Release);
            ffi::wake();
        }
    }
    fn record(&self) -> String {
        let state = self.status.lock().unwrap().state.clone();
        let mut text = self.screen.lock().unwrap().record();
        if state.failed {
            text.push_str("[SSH] ");
            text.push_str(&state.detail);
            text.push('\n');
        }
        text
    }
    fn preserve_prior(&self) {
        let mut prior = self.prior.lock().unwrap();
        if let Some((old, marker)) = prior.take() {
            old.preserve_prior();
            let text = old.record();
            self.screen.lock().unwrap().remember(text, &marker);
        }
    }
    pub fn feed(&self, data: &[u8]) {
        {
            let mut screen = self.screen.lock().unwrap();
            let mut logger = self.logger.lock().unwrap();
            if logger.is_closed() {
                return;
            }
            screen.feed(data);
            logger.push(data);
        }
        self.dirty.store(true, std::sync::atomic::Ordering::Release);
        SCREEN_WAKE.set(true);
        ffi::wake()
    }
    fn reply(&self, id: Token, phase: Phase) -> Option<Reply> {
        let mut p = self.status.lock().unwrap();
        if p.state.id != id || p.state.phase != phase {
            return None;
        }
        p.state.phase = Phase::Connecting;
        p.state.detail.clear();
        p.pending.take()
    }
}
pub(crate) fn clean_notice(text: &str) -> String {
    struct Notice(String);
    impl alacritty_terminal::vte::Perform for Notice {
        fn print(&mut self, ch: char) {
            if !ch.is_control() {
                self.0.push(ch);
            }
        }
        fn execute(&mut self, byte: u8) {
            if byte == b'\n' {
                self.0.push('\n');
            }
        }
    }
    let mut out = Notice(String::new());
    // VTE implements 7-bit escapes; normalize Unicode C1 equivalents first.
    let mut input = String::with_capacity(text.len());
    for ch in text.chars() {
        if matches!(ch, '\u{90}' | '\u{98}' | '\u{9b}'..='\u{9f}') {
            input.push('\x1b');
            input.push(char::from(ch as u8 - 0x40));
        } else {
            input.push(ch);
        }
    }
    alacritty_terminal::vte::Parser::new().advance(&mut out, input.as_bytes());
    out.0
}

pub struct SearchSource(Arc<Link>);
impl SearchSource {
    pub fn text(&self) -> String {
        self.0.preserve_prior();
        self.0.record()
    }
}

pub struct Core {
    root: PathBuf,
    pub(crate) link: Arc<Link>,
    size: watch::Sender<Size>,
    tx: mpsc::Sender<Vec<u8>>,
    task: Option<JoinHandle<()>>,
    runtime: Arc<Runtime>,
    saved: Arc<Mutex<String>>,
    endpoint: Option<(String, u16)>,
    limits: (u32, u32),
    highlight: crate::highlight::HighlightRules,
    log_config: crate::logger::LogConfig,
    log_paused: bool,
    sftp: bool,
}
fn shared_runtime() -> Arc<Runtime> {
    thread_local! {
        static WORKERS: std::cell::RefCell<std::sync::Weak<Runtime>> = const {std::cell::RefCell::new(std::sync::Weak::new())};
    }
    WORKERS.with_borrow_mut(|slot| {
        if let Some(rt) = slot.upgrade() {
            return rt;
        }
        let rt = Arc::new(
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .unwrap(),
        );
        *slot = Arc::downgrade(&rt);
        rt
    })
}
fn next_session() -> u64 {
    static IDS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    IDS.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}
pub fn new_core(root: String) -> Box<Core> {
    let size = Size(80, 24);
    let root_path = PathBuf::from(root);
    let log_config = crate::logger::LogConfig::from_settings(
        &root_path,
        false,
        "",
        crate::logger::DEFAULT_BUFFER_MIB,
        crate::logger::DEFAULT_FLUSH_SECS,
    );
    Box::new(Core {
        root: root_path,
        link: Arc::new(Link::new(
            Token::default(),
            size,
            None,
            log_config.clone(),
            String::new(),
            0,
            true,
        )),
        size: watch::channel(size).0,
        tx: mpsc::channel(1).0,
        task: None,
        runtime: shared_runtime(),
        saved: Default::default(),
        endpoint: None,
        limits: (2048, 4),
        highlight: crate::highlight::HighlightRules::default(),
        log_config,
        log_paused: false,
        sftp: true,
    })
}
impl Core {
    pub fn screen_changed(&self) -> bool {
        self.link
            .dirty
            .swap(false, std::sync::atomic::Ordering::AcqRel)
    }
    pub(crate) fn endpoint(&self) -> Option<&(String, u16)> {
        self.endpoint.as_ref()
    }
    pub fn state(&self) -> State {
        self.link.status.lock().unwrap().state.clone()
    }
    pub fn peer_ip(&self) -> String {
        self.link
            .status
            .lock()
            .unwrap()
            .peer
            .map(|ip| ip.to_string())
            .unwrap_or_default()
    }
    pub fn set_sftp(&mut self, enabled: bool) {
        self.sftp = enabled;
    }
    pub fn sftp_enabled(&self) -> bool {
        self.sftp
    }
    pub(crate) fn verified_target(&self, id: Token) -> Option<(&str, u16, String)> {
        let p = self.link.status.lock().unwrap();
        let (host, port) = self.endpoint.as_ref()?;
        (p.state.id == id && p.state.phase == Phase::Login && !p.fingerprint.is_empty())
            .then(|| (host.as_str(), *port, p.fingerprint.clone()))
    }
    pub fn auth_sequence(&self) -> u64 {
        self.link.status.lock().unwrap().auth_sequence
    }
    pub(crate) fn verified_online_target(
        &self,
        id: Token,
        seq: u64,
        user: &str,
    ) -> Option<(&str, u16, String)> {
        let p = self.link.status.lock().unwrap();
        let (host, port) = self.endpoint.as_ref()?;
        (p.state.phase == Phase::Online && Self::authenticated_as(&p, id, seq, user))
            .then(|| (host.as_str(), *port, p.fingerprint.clone()))
    }
    pub(crate) fn authenticated_login(
        &self,
        id: Token,
        seq: u64,
        user: &str,
        fingerprint: &str,
    ) -> bool {
        let p = self.link.status.lock().unwrap();
        p.state.reached_shell
            && Self::authenticated_as(&p, id, seq, user)
            && p.authenticated_fp == fingerprint
    }
    fn authenticated_as(p: &Progress, id: Token, seq: u64, user: &str) -> bool {
        p.state.id == id
            && p.auth_sequence == seq
            && p.account.as_str() == user
            && !p.authenticated_fp.is_empty()
            && p.authenticated_fp == p.fingerprint
    }
    pub fn account(&self) -> String {
        self.link.status.lock().unwrap().account.to_string()
    }
    pub fn set_restored_output(&self, id: Token, text: String) {
        let state = self.state();
        if state.id == id
            && id.attempt == 0
            && state.phase == Phase::Closed
            && text.len() <= crate::terminal::RECOVERY_BYTES
        {
            self.link.screen.lock().unwrap().set_restored(text);
        }
    }
    pub fn restore_tab(&mut self, host: String, port: u16) -> bool {
        if self.state().phase != Phase::Idle || !crate::trust::valid_target(&host, port) {
            return false;
        }
        self.endpoint = Some((host, port));
        let mut status = self.link.status.lock().unwrap();
        status.state.id.session = next_session();
        status.state.phase = Phase::Closed;
        true
    }
    pub fn start(&mut self, host: String, port: u16, again: bool, stamp: String) -> bool {
        self.launch(Russh, host, port, again, stamp)
    }
    fn launch(
        &mut self,
        engine: impl Engine,
        host: String,
        port: u16,
        again: bool,
        stamp: String,
    ) -> bool {
        let state = self.state();
        if !matches!(state.phase, Phase::Idle | Phase::Closed)
            || !crate::trust::valid_target(&host, port)
        {
            return false;
        }
        let id = if again {
            if self.endpoint.as_ref() != Some(&(host.clone(), port)) {
                return false;
            }
            Token {
                attempt: state.id.attempt + 1,
                ..state.id
            }
        } else {
            Token {
                session: next_session(),
                attempt: 1,
            }
        };
        self.endpoint = Some((host.clone(), port));
        let (tx, input) = mpsc::channel(128);
        let size = self.size.subscribe();
        let sftp = self.sftp;
        let link = Arc::new(Link::new(
            id,
            *size.borrow(),
            Some(tx.clone()),
            self.log_config.clone(),
            host.clone(),
            port,
            sftp,
        ));
        if self.log_paused {
            link.logger.lock().unwrap().set_paused(true);
        }
        {
            let mut screen = link.screen.lock().unwrap();
            screen.set_limits(self.limits.0, self.limits.1);
            screen.set_highlight(self.highlight.clone());
        }
        if let Ok(ip) = host.parse() {
            link.set_peer(ip);
        }
        let old = std::mem::replace(&mut self.link, link.clone());
        let old_wait = {
            let _screen = old.screen.lock().unwrap();
            let mut wait = old.logger.lock().unwrap().begin_finish();
            if let Some(prev) = old.pending_finish.lock().unwrap().take() {
                wait.merge(prev);
            }
            wait
        };
        if !old_wait.is_empty() {
            *link.pending_finish.lock().unwrap() = Some(old_wait);
        }
        self.tx = tx;
        link.publish(Phase::Connecting, String::new(), None);
        let keys = crate::paths::resolve_data_entry(&self.root, "hosts");
        if again && state.id.attempt != 0 {
            let label = if host.contains(':') {
                format!("[{host}]")
            } else {
                host.clone()
            };
            *link.prior.lock().unwrap() = Some((old, format!("{stamp} [{label}:{port}]")));
        }
        self.task = Some(self.runtime.spawn(async move {
            link.preserve_prior();
            let result = engine
                .run(Connection {
                    host,
                    port,
                    keys,
                    link: link.clone(),
                    input,
                    size,
                    sftp,
                })
                .await;
            link.close(result.err().unwrap_or_else(|| "Remote shell ended".into()));
        }));
        true
    }
    pub fn approve(&self, id: Token) -> bool {
        match self.link.reply(id, Phase::HostKey) {
            Some(Reply::Key(tx)) => tx.send(true).is_ok(),
            _ => false,
        }
    }
    pub fn reject(&self, id: Token) -> bool {
        match self.link.reply(id, Phase::HostKey) {
            Some(Reply::Key(tx)) => tx.send(false).is_ok(),
            _ => false,
        }
    }
    pub fn login(&self, id: Token, user: String, password: String) -> bool {
        self.submit_login(
            id,
            user,
            LoginMethod::Password(Zeroizing::new(password)),
            None,
        )
        .is_some()
    }
    pub fn login_key(
        &self,
        id: Token,
        user: String,
        key: String,
        from_file: bool,
        passphrase: String,
    ) -> bool {
        self.submit_login(
            id,
            user,
            LoginMethod::PrivateKey {
                key: Zeroizing::new(key),
                from_file,
                passphrase: Zeroizing::new(passphrase),
            },
            None,
        )
        .is_some()
    }
    pub(crate) fn submit_login(
        &self,
        id: Token,
        user: String,
        method: LoginMethod,
        expected_fp: Option<&str>,
    ) -> Option<u64> {
        let mut p = self.link.status.lock().unwrap();
        if p.state.id != id
            || p.state.phase != Phase::Login
            || expected_fp.is_some_and(|fp| fp != p.fingerprint)
        {
            return None;
        }
        let Some(Reply::Login(tx)) = p.pending.take() else {
            return None;
        };
        p.state.phase = Phase::Connecting;
        p.state.detail.clear();
        tx.send((Zeroizing::new(user), method, p.fingerprint.clone()))
            .ok()?;
        Some(p.auth_sequence)
    }
    pub fn stop(&mut self, id: Token) {
        if self.state().id != id {
            return;
        }
        self.link.remote.shutdown();
        self.link.close("Cancelled / disconnected locally".into());
        if let Some(task) = self.task.take() {
            self.runtime.spawn(async move {
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                task.abort();
            });
        }
    }
    pub fn append_notice(&self, id: Token, text: String) {
        if self.state().id == id && !text.is_empty() && text.len() <= 4096 {
            let text = clean_notice(&text);
            let terminal = text.replace('\n', "\r\n");
            {
                let mut screen = self.link.screen.lock().unwrap();
                let mut logger = self.link.logger.lock().unwrap();
                screen.feed(terminal.as_bytes());
                if !logger.is_closed() {
                    logger.push(text.as_bytes());
                }
            }
            self.link
                .dirty
                .store(true, std::sync::atomic::Ordering::Release);
            ffi::wake();
        }
    }
    pub fn input(&self, id: Token, data: Vec<u8>) -> bool {
        let p = self.link.status.lock().unwrap();
        p.state.id == id
            && p.state.phase == Phase::Online
            && data.len() <= 65536
            && self.tx.try_send(data).is_ok()
    }
    pub fn resize(&mut self, cols: u32, rows: u32) {
        let size = Size(cols.clamp(2, 500), rows.clamp(1, 250));
        if *self.size.borrow() != size {
            self.link.screen.lock().unwrap().resize(size);
            self.size.send_replace(size);
        }
    }
    pub fn set_limits(&mut self, lines: u32, mib: u32) {
        self.limits = (lines, mib);
        self.link.screen.lock().unwrap().set_limits(lines, mib);
    }
    pub fn set_highlight(&mut self, enabled: bool, warn: String, error: String, critical: String) {
        let rules = crate::highlight::HighlightRules::new(enabled, &warn, &error, &critical);
        self.highlight = rules.clone();
        self.link.screen.lock().unwrap().set_highlight(rules);
    }
    pub fn set_log_config(&mut self, enabled: bool, dir: String, buffer_mib: u32, flush_secs: u32) {
        let cfg = crate::logger::LogConfig::from_settings(
            &self.root, enabled, &dir, buffer_mib, flush_secs,
        );
        self.log_config = cfg.clone();
        self.link.logger.lock().unwrap().update_config(cfg);
    }
    pub fn set_log_paused(&mut self, paused: bool) {
        self.log_paused = paused;
        self.link.logger.lock().unwrap().set_paused(paused);
    }
    pub fn poll_log_flush(&self, force: bool) -> bool {
        let wait = self.link.logger.lock().unwrap().begin_flush(force);
        wait.wait()
    }
    pub fn start_finish_log(&self) {
        let wait = {
            let _screen = self.link.screen.lock().unwrap();
            self.link.logger.lock().unwrap().begin_finish()
        };
        let mut slot = self.link.pending_finish.lock().unwrap();
        if let Some(existing) = slot.as_mut() {
            existing.merge(wait);
        } else {
            *slot = Some(wait);
        }
    }
    pub fn wait_finish_log(&self, timeout_ms: u32) -> bool {
        let mut wait = {
            let _screen = self.link.screen.lock().unwrap();
            self.link.logger.lock().unwrap().begin_finish()
        };
        if let Some(prev) = self.link.pending_finish.lock().unwrap().take() {
            wait.merge(prev);
        }
        wait.wait_timeout(std::time::Duration::from_millis(timeout_ms as u64))
    }
    pub fn log_status(&self) -> ffi::LogStatus {
        self.link.logger.lock().unwrap().status()
    }
    pub fn scroll(&self, delta: i32) {
        self.link.screen.lock().unwrap().scroll(delta)
    }
    pub fn selected_text(
        &self,
        start_line: i32,
        start_col: i32,
        end_line: i32,
        end_col: i32,
    ) -> String {
        self.link
            .screen
            .lock()
            .unwrap()
            .selected_text(start_line, start_col, end_line, end_col)
    }
    pub fn selected_text_limited(
        &self,
        start_line: i32,
        start_col: i32,
        end_line: i32,
        end_col: i32,
        max_lines: u32,
        max_bytes: u32,
    ) -> String {
        self.link.screen.lock().unwrap().selected_text_limited(
            start_line,
            start_col,
            end_line,
            end_col,
            max_lines as usize,
            max_bytes as usize,
        )
    }
    pub fn frame(&self) -> Frame {
        self.link.screen.lock().unwrap().snapshot()
    }
    pub fn modes(&self) -> Modes {
        let m = self.link.screen.lock().unwrap().mode();
        Modes {
            paste: m.contains(TermMode::BRACKETED_PASTE),
            mouse: m.intersects(TermMode::MOUSE_MODE),
            sgr: m.contains(TermMode::SGR_MOUSE),
            app_cursor: m.contains(TermMode::APP_CURSOR),
        }
    }
    pub fn search_source(&self) -> Box<SearchSource> {
        Box::new(SearchSource(self.link.clone()))
    }
    pub fn previous(&self, index: u32) -> ffi::HistoryPage {
        self.link.screen.lock().unwrap().previous(index)
    }
    pub fn ai_recent_output(&self, max_lines: u32) -> ffi::AiExtract {
        self.link.screen.lock().unwrap().ai_recent_output(max_lines)
    }
    pub fn save(&self, path: String) -> bool {
        let mut status = self.saved.lock().unwrap();
        if !status.is_empty() {
            return false;
        }
        *status = "busy".into();
        let saved = self.saved.clone();
        let link = self.link.clone();
        self.runtime.spawn_blocking(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(
                || -> std::io::Result<()> {
                    link.preserve_prior();
                    let text = link.record();
                    let path = PathBuf::from(path);
                    let dir = path
                        .parent()
                        .ok_or_else(|| std::io::Error::other("Invalid path"))?;
                    let mut f = tempfile::NamedTempFile::new_in(dir)?;
                    f.write_all(text.as_bytes())?;
                    f.as_file().sync_all()?;
                    f.persist_noclobber(path)?;
                    Ok(())
                },
            ));
            *saved.lock().unwrap() = if matches!(result, Ok(Ok(()))) {
                "Saved UTF-8".into()
            } else {
                "Save failed. Choose a new, writable filename.".into()
            };
            #[cfg(test)]
            link.changed.notify_one();
            ffi::wake()
        });
        true
    }
    pub fn save_result(&self) -> String {
        let mut result = self.saved.lock().unwrap();
        if *result == "busy" {
            return String::new();
        }
        std::mem::take(&mut *result)
    }
}
impl Drop for Core {
    fn drop(&mut self) {
        self.stop(self.state().id)
    }
}

#[cfg(test)]
mod tests;
