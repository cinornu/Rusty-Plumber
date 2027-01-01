#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]
mod ai;
mod book;
mod crash;
mod files;
mod highlight;
mod logger;
mod mcp;
mod monitor;
mod paths;
use ai::{AiHub, new_ai_hub, sanitize_and_cap as ai_sanitize_text};
use book::{Book, open_book};
use crash::record_crash;
use paths::{check_mcp_config_path, write_mcp_config};
use std::{
    io,
    path::{Path, PathBuf},
    sync::OnceLock,
};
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
mod update;
mod vault;
use session::{Core, SearchSource, new_core, take_screen_wake};
use settings::{load_settings, parse_art, store_settings};
#[cfg(feature = "self-test")]
use update::new_test_update_hub;
use update::{UpdateHub, new_update_hub};
use vault::{MasterJob, Vault, new_vault};

// Keep the Rust test helper available without generating a C++ bridge for it in slim builds.
#[cfg(not(feature = "self-test"))]
const _: fn(String) -> Box<UpdateHub> = update::new_test_update_hub;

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
        sftp: bool,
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
        disabled: bool,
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
        inverse: bool,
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
        alt_screen: bool,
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
    #[derive(Clone, Default)]
    struct UpdateStatus {
        configured: bool,
        can_self_install: bool,
        recovery_blocked: bool,
        busy: bool,
        state: u8,
        current_version: String,
        available_version: String,
        release_url: String,
        notes: String,
        package_size: u64,
        last_check: i64,
        last_attempt: i64,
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
        is_key: bool,
    }
    extern "Rust" {
        type UpdateHub;
        fn new_update_hub(root: String, selected: String) -> Box<UpdateHub>;
        #[cfg(feature = "self-test")]
        fn new_test_update_hub(root: String) -> Box<UpdateHub>;
        fn set_config(self: &UpdateHub, mode: u8, last_check: i64, last_attempt: i64);
        fn set_channel(self: &UpdateHub, channel: String);
        fn cancel_update_check(self: &UpdateHub);
        fn set_log_dir(self: &UpdateHub, dir: String);
        fn mark_settings_readonly(self: &UpdateHub);
        fn confirm_healthy_startup(self: &UpdateHub);
        fn check_updates(self: &UpdateHub, manual: bool, complete: bool) -> bool;
        fn download_update(self: &UpdateHub) -> bool;
        fn cancel_staged_update(self: &UpdateHub) -> bool;
        fn apply_staged_on_exit(self: &UpdateHub) -> bool;
        fn apply_staged_and_relaunch(self: &UpdateHub) -> bool;
        fn status(self: &UpdateHub) -> UpdateStatus;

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
        fn take_migration_warning(self: &mut Vault) -> bool;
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
        fn remember_key_login(
            self: &mut Vault,
            core: &Core,
            id: Token,
            user: String,
            key: String,
            from_file: bool,
            passphrase: String,
            automatic: bool,
        ) -> bool;
        fn save_key_account(
            self: &mut Vault,
            core: &Core,
            id: Token,
            sequence: u64,
            user: String,
            key: String,
            passphrase: String,
            automatic: bool,
        ) -> bool;
        fn add_password_account(
            self: &mut Vault,
            core: &Core,
            id: Token,
            user: String,
            password: String,
        ) -> u64;
        fn finish_login(self: &mut Vault, core: &Core) -> bool;
        fn cancel_remember(self: &mut Vault, id: Token);
        fn edit_account(
            self: &mut Vault,
            id: u64,
            user: String,
            password: String,
            automatic: bool,
        ) -> bool;
        fn edit_key_account(
            self: &mut Vault,
            id: u64,
            user: String,
            key: String,
            passphrase: String,
            clear_passphrase: bool,
            automatic: bool,
        ) -> bool;
        fn delete_account(self: &mut Vault, id: u64) -> bool;
        fn history_bytes(cols: u32, rows: u32, history: u32, archive_mib: u32) -> u64;
        fn app_version() -> &'static str;
        fn record_crash(kind: String, detail: String);
        type Book;
        fn open_book(root: String) -> Box<Book>;
        fn sites(self: &Book, seen: u64) -> Sites;
        fn change(self: &Book, op: BookOp, host: String, port: u16, alias: String) -> bool;
        fn visit(self: &Book, host: String, port: u16, sftp: bool) -> bool;
        type Core;
        fn set_active(self: &Core, active: bool);
        fn set_sftp(self: &mut Core, enabled: bool);
        fn sftp_enabled(self: &Core) -> bool;
        fn system(self: &Core) -> SystemInfo;
        fn panel(self: &Core, revision: u64) -> Panel;
        fn panel_changed(self: &Core) -> bool;
        fn take_screen_wake() -> bool;
        fn file_action(
            self: &Core,
            id: Token,
            revision: u64,
            op: FileOp,
            name: String,
            local: String,
        ) -> bool;
        fn file_transfer(
            self: &Core,
            id: Token,
            revision: u64,
            upload: bool,
            items: Vec<String>,
            expected_dirs: Vec<bool>,
            local_dir: String,
        ) -> bool;
        fn screen_changed(self: &Core) -> bool;
        fn new_core(root: String) -> Box<Core>;
        fn set_restored_output(self: &Core, id: Token, text: String);
        fn restore_tab(self: &mut Core, host: String, port: u16) -> bool;
        fn start(self: &mut Core, host: String, port: u16, again: bool, stamp: String) -> bool;
        fn state(self: &Core) -> State;
        fn peer_ip(self: &Core) -> String;
        fn account(self: &Core) -> String;
        fn auth_sequence(self: &Core) -> u64;
        fn approve(self: &Core, id: Token) -> bool;
        fn reject(self: &Core, id: Token) -> bool;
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
        fn append_notice(self: &Core, id: Token, text: String);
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
        fn selected_text(
            self: &Core,
            start_line: i32,
            start_col: i32,
            end_line: i32,
            end_col: i32,
        ) -> String;
        fn selected_text_limited(
            self: &Core,
            start_line: i32,
            start_col: i32,
            end_line: i32,
            end_col: i32,
            max_lines: u32,
            max_bytes: u32,
        ) -> String;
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
        fn disconnect_all(self: &AiHub);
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
        fn check_mcp_config_path(path: &str) -> bool;
        fn write_mcp_config(path: &str, json: &str) -> Result<()>;
        type Recovery;
        fn open_recovery(root: String) -> Result<Box<Recovery>>;
        fn read_workspace(self: &Recovery) -> Result<String>;
        fn save_workspace(self: &mut Recovery, data: String, clean: bool) -> Result<i64>;
        fn clear_workspace(self: &mut Recovery) -> Result<()>;
        fn parse_art(text: &str) -> Result<Vec<ArtSpan>>;
        fn load_settings(root: String) -> Result<String>;
        fn store_settings(root: String, data: String) -> Result<()>;
        fn default_fps() -> u32;
        fn startup_error() -> String;
        fn resolved_root() -> String;
        fn custom_data_dir() -> bool;
        fn settings_file_path(root: String) -> String;
        fn data_dir_path(root: String) -> String;
    }
}
fn default_fps() -> u32 {
    60
}
static STARTUP_ERROR: OnceLock<String> = OnceLock::new();
static RESOLVED_ROOT: OnceLock<String> = OnceLock::new();
static CUSTOM_DATA_DIR: OnceLock<bool> = OnceLock::new();

fn startup_error() -> String {
    STARTUP_ERROR.get().cloned().unwrap_or_default()
}

fn resolved_root() -> String {
    RESOLVED_ROOT.get().cloned().unwrap_or_default()
}

fn custom_data_dir() -> bool {
    CUSTOM_DATA_DIR.get().copied().unwrap_or_default()
}

fn settings_file_path(root: String) -> String {
    paths::settings_write_path(Path::new(&root))
        .to_string_lossy()
        .into_owned()
}

fn data_dir_path(root: String) -> String {
    paths::data_dir(Path::new(&root))
        .to_string_lossy()
        .into_owned()
}

#[derive(Debug, Default)]
struct Options {
    mcp: bool,
    test: bool,
    safe: bool,
    recover_update: bool,
    verify_install: bool,
    data_dir: Option<PathBuf>,
}

fn parse_options(mut args: impl Iterator<Item = String>) -> io::Result<Options> {
    let mut options = Options::default();
    while let Some(arg) = args.next() {
        let path = match arg.as_str() {
            "--mcp" => {
                options.mcp = true;
                continue;
            }
            "--self-test" => {
                options.test = true;
                continue;
            }
            "--cpu" => {
                options.safe = true;
                continue;
            }
            "--recover-update" => {
                options.recover_update = true;
                continue;
            }
            "--verify-install" => {
                options.verify_install = true;
                continue;
            }
            "--data-dir" => args.next().filter(|v| !v.starts_with("--")),
            value => {
                let Some(path) = value.strip_prefix("--data-dir=") else {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "Supported options: --cpu, --self-test, --mcp, --recover-update, --verify-install, --data-dir <path>",
                    ));
                };
                Some(path.to_owned())
            }
        };
        options.data_dir = Some(
            path.filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidInput, "--data-dir requires a path")
                })?,
        );
    }
    Ok(options)
}

fn run() -> io::Result<i32> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let headless_error = args.iter().any(|arg| {
        arg == "--mcp"
            || arg == "--self-test"
            || arg == "--recover-update"
            || arg == "--verify-install"
    });
    let safe = args.iter().any(|arg| arg == "--cpu");
    let result = (|| {
        let args = args
            .into_iter()
            .map(|arg| {
                arg.into_string().map_err(|_| {
                    io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "Arguments must be valid Unicode",
                    )
                })
            })
            .collect::<io::Result<Vec<_>>>()?;
        let options = parse_options(args.into_iter())?;
        if !cfg!(feature = "self-test") && options.test {
            eprintln!("Rusty Plumber: --self-test is not available in this build");
            return Ok(2);
        }
        if options.verify_install {
            // Minimal post-update load/version check for detached updater helper (no GUI window).
            println!("rusty-plumber {}", app_version());
            return Ok(0);
        }
        if options.test && !options.mcp {
            // Self-test supplies its own isolated root in run_ui.
            return Ok(ffi::run_ui(true, options.safe));
        }
        crash::install();

        let explicit = options.data_dir.is_some();
        let selected = options
            .data_dir
            .map_or_else(paths::resolve_portable_root, Ok)?;
        if options.recover_update {
            let root = paths::normalize_root(&selected)?;
            crash::set_log_root(&root);
            return update::recover_update_cli(&root);
        }
        if options.mcp {
            if let Ok(root) = paths::normalize_root(&selected) {
                crash::set_log_root(&root);
            }
            return mcp::run_stdio(Some(&selected));
        }
        let root = paths::normalize_root(&selected)?;
        crash::set_log_root(&root);
        let root = root.into_os_string().into_string().map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "Portable root must be valid Unicode",
            )
        })?;
        let _ = RESOLVED_ROOT.set(root.clone());
        let _ = CUSTOM_DATA_DIR.set(explicit);
        Ok(update::run_gui_startup(std::path::Path::new(&root), || {
            ffi::run_ui(false, options.safe)
        }))
    })();
    match result {
        Err(error) if !headless_error => {
            crash::record_crash_str("startup-error", &error.to_string());
            let _ = STARTUP_ERROR.set(error.to_string());
            Ok(ffi::run_ui(false, safe))
        }
        Err(error) => {
            crash::record_crash_str("startup-error", &error.to_string());
            Err(error)
        }
        result => result,
    }
}

fn main() {
    let status = run().unwrap_or_else(|error| {
        eprintln!("Rusty Plumber: {error}");
        1
    });
    std::process::exit(status);
}

const fn app_version() -> &'static str {
    env!("RP_APP_VERSION")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_options_accepts_supported_flags_and_data_dir_forms() {
        for args in [
            ["--cpu", "--self-test", "--mcp", "--data-dir", "sample"].as_slice(),
            ["--cpu", "--self-test", "--mcp", "--data-dir=sample"].as_slice(),
        ] {
            let options = parse_options(args.iter().map(|arg| (*arg).to_owned())).unwrap();
            assert!(options.safe && options.test && options.mcp);
            assert_eq!(options.data_dir.as_deref(), Some(Path::new("sample")));
        }
    }

    #[test]
    fn parse_options_rejects_empty_paths_and_unknown_options() {
        let missing = "--data-dir requires a path";
        let unknown = "Supported options: --cpu, --self-test, --mcp, --recover-update, --verify-install, --data-dir <path>";
        for (args, message) in [
            (["--data-dir"].as_slice(), missing),
            (["--data-dir", ""].as_slice(), missing),
            (["--data-dir", "--cpu"].as_slice(), missing),
            (["--data-dir="].as_slice(), missing),
            (["--datadir", "/tmp/x"].as_slice(), unknown),
            (["--unknown"].as_slice(), unknown),
        ] {
            let error = parse_options(args.iter().map(|arg| (*arg).to_owned())).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
            assert_eq!(error.to_string(), message);
        }
    }
}
