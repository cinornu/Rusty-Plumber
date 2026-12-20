#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]
mod ai;
mod book;
mod files;
mod highlight;
mod logger;
mod mcp;
mod monitor;
use ai::{AiHub, new_ai_hub, sanitize_and_cap as ai_sanitize_text};
use book::{Book, open_book};
mod recovery;
use recovery::{OutputJob, Recovery, open_recovery};
mod session;
mod settings;
mod ssh;
mod storage;
mod terminal;
use terminal::history_bytes;
mod trust;
use trust::{forget_host_key, host_fingerprint, host_keys};
mod vault;
use session::{Core, SearchSource, new_core};
use settings::{load_settings, parse_art, store_settings};
use vault::{MasterJob, Vault, new_vault};

#[cxx_qt::bridge]
mod ffi {
    #[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
    struct Token {
        session: u64,
        attempt: u64,
    }
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    enum Phase {
        Idle,
        Connecting,
        HostKey,
        Login,
        Online,
        Closed,
    }
    #[derive(Clone)]
    struct State {
        id: Token,
        phase: Phase,
        detail: String,
        reached_shell: bool,
        failed: bool,
    }
    #[derive(Clone, Default)]
    struct Site {
        host: String,
        port: u16,
        alias: String,
        favorite: bool,
        seen: i64,
    }
    #[derive(Clone, Default)]
    struct Sites {
        version: u64,
        entries: Vec<Site>,
        failed: bool,
    }
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum BookOp {
        Visit,
        Favorite,
        Unfavorite,
        Forget,
        SetAlias,
        ClearHistory,
    }
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum FileOp {
        Home,
        Parent,
        Enter,
        Navigate,
        Refresh,
        Upload,
        Download,
        Rename,
        Remove,
        Cancel,
    }
    #[derive(Clone, Default)]
    struct Entry {
        name: String,
        directory: bool,
        regular: bool,
        executable: bool,
        size: u64,
    }
    #[derive(Clone, Default)]
    struct SystemInfo {
        cpu: String,
        memory: String,
        users: String,
        failed: bool,
    }
    #[derive(Clone, Default)]
    struct Panel {
        filename: String,
        revision: u64,
        path: String,
        entries: Vec<Entry>,
        message: String,
        busy: bool,
        stale: bool,
        transfer: bool,
        complete: bool,
        done: u64,
        total: u64,
    }
    struct HistoryPage {
        text: String,
        pages: u32,
    }
    struct ArtSpan {
        text: String,
        fg: u32,
        bg: u32,
        bold: bool,
    }
    struct Glyph {
        x: i32,
        y: i32,
        start: usize,
        len: usize,
        fg: u32,
        bg: u32,
        wide: bool,
        bold: bool,
        underline: bool,
        highlight: u8,
    }
    struct Row {
        y: i32,
        text: String,
        tag: u8,
        cells: Vec<Glyph>,
    }
    struct Frame {
        changes: Vec<Row>,
        rows: u32,
        x: i32,
        y: i32,
        cursor: bool,
        bytes: u64,
        offset: u32,
        full: bool,
    }
    struct Modes {
        paste: bool,
        mouse: bool,
        sgr: bool,
        app_cursor: bool,
    }
    struct LogStatus {
        active: bool,
        paused: bool,
        failed: bool,
        written_bytes: u64,
        buffered_bytes: u64,
        dropped_bytes: u64,
        path: String,
        detail: String,
    }
    #[derive(Clone, Default)]
    struct AiExtract {
        text: String,
        lines: u32,
        truncated: bool,
        sensitive_hint: bool,
    }
    #[derive(Clone, Default)]
    struct AiPending {
        request_id: String,
        client_name: String,
        external: bool,
        destination: String,
        scope: String,
        lines: u32,
        purpose: String,
    }
    #[derive(Clone, Default)]
    struct AiStatus {
        enabled: bool,
        locked: bool,
        endpoint: String,
        pending_count: u32,
        active_grants: u32,
        paired_clients: u32,
        failed: bool,
        detail: String,
    }
    unsafe extern "C++" {
        include!("rusty-plumber/app.h");
        fn run_ui(test: bool, safe: bool) -> i32;
        fn wake();
    }
    struct HostKey {
        host: String,
        port: u16,
        fingerprint: String,
    }
    #[derive(Default)]
    struct HostKeys {
        entries: Vec<HostKey>,
        unresolved: u32,
    }
    struct Profile {
        id: u64,
        host: String,
        port: u16,
        user: String,
        automatic: bool,
    }
    extern "Rust" {
        fn host_keys(root: String, known: Sites) -> Result<HostKeys>;
        fn host_fingerprint(root: String, host: String, port: u16) -> Result<String>;
        fn forget_host_key(root: String, host: String, port: u16, expected: String) -> bool;
        type Vault;
        type MasterJob;
        fn new_vault(root: String) -> Box<Vault>;
        fn initialized(self: &Vault) -> bool;
        fn unlocked(self: &Vault) -> bool;
        fn enable_output_key(self: &mut Vault) -> bool;
        type OutputJob;
        fn output_job(self: &Vault) -> Box<OutputJob>;
        fn collect_output(self: &mut OutputJob, id: String, core: &Core);
        fn save_outputs(self: &mut Recovery, job: Box<OutputJob>) -> Result<()>;
        fn clear_outputs(self: &mut Recovery) -> Result<()>;
        fn read_output(self: &OutputJob, id: String, host: String, port: u16) -> Result<String>;
        fn lock_accounts(self: &mut Vault);
        fn reset_accounts(self: &mut Vault) -> bool;
        fn prepare_master(self: &Vault, current: String, next: String) -> Result<Box<MasterJob>>;
        fn derive_master(self: &mut MasterJob) -> bool;
        fn apply_master(self: &mut Vault, job: Box<MasterJob>) -> bool;
        fn profiles(self: &Vault) -> Vec<Profile>;
        fn choices(self: &Vault, core: &Core, id: Token) -> Vec<Profile>;
        fn use_account(self: &Vault, core: &Core, id: Token, selected: u64) -> bool;
        fn remember_login(
            self: &mut Vault,
            core: &Core,
            id: Token,
            user: String,
            password: String,
            automatic: bool,
        ) -> bool;
        fn finish_login(self: &mut Vault, core: &Core) -> bool;
        fn cancel_remember(self: &mut Vault, id: Token);
        fn edit_account(
            self: &mut Vault,
            id: u64,
            user: String,
            password: String,
            automatic: bool,
        ) -> bool;
        fn delete_account(self: &mut Vault, id: u64) -> bool;
        fn history_bytes(cols: u32, rows: u32, history: u32, archive_mib: u32) -> u64;
        fn app_version() -> &'static str;
        type Book;
        fn open_book(root: String) -> Box<Book>;
        fn sites(self: &Book, seen: u64) -> Sites;
        fn change(self: &Book, op: BookOp, host: String, port: u16, alias: String) -> bool;
        type Core;
        fn set_active(self: &Core, active: bool);
        fn system(self: &Core) -> SystemInfo;
        fn panel(self: &Core, revision: u64) -> Panel;
        fn file_action(
            self: &Core,
            id: Token,
            revision: u64,
            op: FileOp,
            name: String,
            local: String,
        ) -> bool;
        fn screen_changed(self: &Core) -> bool;
        fn new_core(root: String) -> Box<Core>;
        fn set_restored_output(self: &Core, id: Token, text: String);
        fn restore_tab(self: &mut Core, host: String, port: u16) -> bool;
        fn start(self: &mut Core, host: String, port: u16, again: bool, stamp: String) -> bool;
        fn state(self: &Core) -> State;
        fn peer_ip(self: &Core) -> String;
        fn account(self: &Core) -> String;
        fn approve(self: &Core, id: Token) -> bool;
        fn login(self: &Core, id: Token, user: String, password: String) -> bool;
        fn login_key(
            self: &Core,
            id: Token,
            user: String,
            key: String,
            from_file: bool,
            passphrase: String,
        ) -> bool;
        fn stop(self: &mut Core, id: Token);
        fn input(self: &Core, id: Token, data: Vec<u8>) -> bool;
        fn resize(self: &mut Core, cols: u32, rows: u32);
        fn set_limits(self: &mut Core, lines: u32, mib: u32);
        fn set_highlight(
            self: &mut Core,
            enabled: bool,
            warn: String,
            error: String,
            critical: String,
        );
        fn set_log_config(
            self: &mut Core,
            enabled: bool,
            dir: String,
            buffer_mib: u32,
            flush_secs: u32,
        );
        fn set_log_paused(self: &mut Core, paused: bool);
        fn poll_log_flush(self: &Core, force: bool) -> bool;
        fn start_finish_log(self: &Core);
        fn wait_finish_log(self: &Core, timeout_ms: u32) -> bool;
        fn log_status(self: &Core) -> LogStatus;
        fn scroll(self: &Core, delta: i32);
        fn frame(self: &Core) -> Frame;
        fn modes(self: &Core) -> Modes;
        type SearchSource;
        fn search_source(self: &Core) -> Box<SearchSource>;
        fn text(self: &SearchSource) -> String;
        fn previous(self: &Core, index: u32) -> HistoryPage;
        fn ai_recent_output(self: &Core, max_lines: u32) -> AiExtract;
        fn save(self: &Core, path: String) -> bool;
        fn save_result(self: &Core) -> String;
        type AiHub;
        fn new_ai_hub(root: String) -> Box<AiHub>;
        fn set_enabled(self: &mut AiHub, enabled: bool) -> bool;
        fn set_locked(self: &AiHub, locked: bool);
        fn set_screen_locked(self: &AiHub, locked: bool);
        fn pairing_code(self: &AiHub) -> String;
        fn local_pairing_code(self: &AiHub) -> String;
        fn regenerate_pairing_code(self: &AiHub) -> String;
        fn revoke_all(self: &AiHub);
        fn revoke_session(self: &AiHub, id: Token);
        fn invalidate_session(self: &AiHub, id: Token);
        fn active_grants_for_session(self: &AiHub, id: Token) -> u32;
        fn has_pending(self: &AiHub, request_id: String) -> bool;
        fn next_pending(self: &AiHub) -> AiPending;
        fn approve(
            self: &AiHub,
            request_id: String,
            id: Token,
            text: String,
            external_confirmed: bool,
            initial_truncated: bool,
            require_online: bool,
        ) -> bool;
        fn deny(self: &AiHub, request_id: String);
        fn status(self: &AiHub) -> AiStatus;
        fn ai_sanitize_text(raw: &str, max_lines: u32) -> AiExtract;
        type Recovery;
        fn open_recovery(root: String) -> Result<Box<Recovery>>;
        fn read_workspace(self: &Recovery) -> Result<String>;
        fn save_workspace(self: &mut Recovery, data: String, clean: bool) -> Result<i64>;
        fn clear_workspace(self: &mut Recovery) -> Result<()>;
        fn parse_art(text: &str) -> Result<Vec<ArtSpan>>;
        fn load_settings(root: String) -> Result<String>;
        fn store_settings(root: String, data: String) -> Result<()>;
        fn default_fps() -> u32;
    }
}
fn default_fps() -> u32 {
    60
}
fn main() {
    if std::env::args().any(|a| a == "--mcp") {
        std::process::exit(mcp::run_stdio());
    }
    std::process::exit(ffi::run_ui(
        std::env::args().any(|a| a == "--self-test"),
        std::env::args().any(|a| a == "--cpu"),
    ));
}

fn app_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}
