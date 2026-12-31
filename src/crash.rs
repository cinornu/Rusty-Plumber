use std::{
    backtrace::Backtrace,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

const MAX_CRASH_LOGS: usize = 20;
const MAX_DETAIL_BYTES: usize = 4096;
const MAX_BACKTRACE_BYTES: usize = 56 * 1024;
const MAX_REPORT_BYTES: usize = 64 * 1024;

static CRASH_DIR: OnceLock<PathBuf> = OnceLock::new();
static INSTALLED: AtomicBool = AtomicBool::new(false);
static IN_HANDLER: AtomicBool = AtomicBool::new(false);
static SEQUENCE: AtomicU64 = AtomicU64::new(1);

fn default_crash_dir() -> PathBuf {
    if let Ok(exe) = std::env::current_exe()
        && let Some(parent) = exe.parent()
    {
        return parent.join("userdata").join("logs");
    }
    std::env::temp_dir().join("rusty-plumber-logs")
}

fn current_crash_dir() -> PathBuf {
    CRASH_DIR.get().cloned().unwrap_or_else(default_crash_dir)
}

pub fn set_log_root(root: &Path) {
    let dir = crate::paths::logs_dir(root);
    if CRASH_DIR.set(dir.clone()).is_ok() {
        platform::install(&dir);
        prune_old_crash_logs(&dir);
    }
}

fn sanitize_text(input: &str, max_bytes: usize) -> String {
    const REDACTED: &str = "[redacted]";
    let mut out = String::with_capacity(input.len().min(max_bytes));
    // Strip terminal sequences as well as bare controls before inspecting secret markers.
    let bounded: String = input.chars().take(max_bytes.saturating_add(128)).collect();
    let clean = crate::session::clean_notice(&bounded);
    let lower = clean.to_ascii_lowercase();
    let markers = [
        "private key",
        "privatekey",
        "private_key",
        "putty-user-key-file",
        "-----begin",
        "password",
        "passwd",
        "passphrase",
        "token",
        "authorization",
        "bearer ",
        "cookie",
        "secret",
        "api key",
        "api_key",
        "api-key",
        "apikey",
        "credential",
        "pwd=",
        "pwd:",
        "ghp_",
        "github_pat_",
        "xoxb-",
        "xoxp-",
        "sk-",
        "eyj",
    ];
    if markers.iter().any(|marker| lower.contains(marker))
        || lower
            .split_whitespace()
            .any(|word| word.contains("://") && word.contains('@'))
        || clean.lines().any(|line| {
            let line = line.trim();
            line.len() >= 40
                && line
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"+/=_-".contains(&b))
        })
    {
        out.push_str(&REDACTED[..REDACTED.len().min(max_bytes)]);
        return out;
    }
    for ch in clean.chars() {
        if out.len() + ch.len_utf8() > max_bytes {
            break;
        }
        out.push(ch);
    }
    out
}

fn format_utc_stamp(secs: u64) -> (String, String) {
    // Civil date from Unix epoch (Howard Hinnant's algorithm, no external crate).
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = rem / 3600;
    let min = (rem % 3600) / 60;
    let sec = rem % 60;

    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };

    let iso = format!("{y:04}-{m:02}-{d:02}T{hour:02}:{min:02}:{sec:02}Z");
    let compact = format!("{y:04}{m:02}{d:02}-{hour:02}{min:02}{sec:02}");
    (iso, compact)
}

fn prune_old_crash_logs(dir: &Path) {
    if crate::paths::check_directory(dir).is_err() {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(SystemTime, String)> = entries
        .filter_map(|e| e.ok())
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            if !name.starts_with("crash-") || !name.ends_with(".log") {
                return None;
            }
            let meta = fs::symlink_metadata(entry.path()).ok()?;
            if !meta.is_file() || meta.file_type().is_symlink() {
                return None;
            }
            Some((meta.modified().ok()?, name))
        })
        .collect();
    if files.len() <= MAX_CRASH_LOGS {
        return;
    }
    files.sort();
    let excess = files.len() - MAX_CRASH_LOGS;
    for (_, old) in &files[..excess] {
        let _ = fs::remove_file(dir.join(old));
    }
}

pub(crate) fn write_crash_report(
    dir: &Path,
    kind: &str,
    detail: &str,
    backtrace: &str,
) -> io::Result<PathBuf> {
    let epoch = crash_epoch();
    let (iso, compact) = format_utc_stamp(epoch);
    let pid = std::process::id();
    let seq = SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let name = format!("crash-{compact}-{pid}-{seq}.log");
    let path = dir.join(&name);

    let clean_kind = sanitize_text(kind, 64);
    let clean_detail = sanitize_text(detail, MAX_DETAIL_BYTES);
    let clean_bt = sanitize_text(backtrace, MAX_BACKTRACE_BYTES);

    let mut report = format!(
        "=== Rusty Plumber Crash Report ===\n\
         timestamp_utc: {iso} ({epoch})\n\
         version: {}\n\
         os: {} ({})\n\
         pid: {pid}\n\
         kind: {clean_kind}\n\
         detail: {clean_detail}\n",
        crate::app_version(),
        std::env::consts::OS,
        std::env::consts::ARCH,
    );
    if !clean_bt.trim().is_empty() {
        report.push_str("\n--- Backtrace ---\n");
        report.push_str(&clean_bt);
        if !report.ends_with('\n') {
            report.push('\n');
        }
    }
    if report.len() > MAX_REPORT_BYTES {
        let mut cut = MAX_REPORT_BYTES;
        while cut > 0 && !report.is_char_boundary(cut) {
            cut -= 1;
        }
        report.truncate(cut);
        report.push_str("\n[truncated]\n");
    }

    #[cfg(unix)]
    let mut file = platform::create_report(dir, &name)?;
    #[cfg(not(unix))]
    let mut file = {
        crate::paths::ensure_directory(dir)?;
        crate::paths::check_entry(&path)?;
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?
    };
    file.write_all(report.as_bytes())?;
    let _ = file.sync_all();
    prune_old_crash_logs(dir);
    Ok(path)
}

pub fn record_crash(kind: String, detail: String) {
    if IN_HANDLER.swap(true, Ordering::SeqCst) {
        return;
    }
    let dir = current_crash_dir();
    let bt = Backtrace::force_capture().to_string();
    let _ = write_crash_report(&dir, &kind, &detail, &bt);
    IN_HANDLER.store(false, Ordering::SeqCst);
}

pub fn record_crash_str(kind: &str, detail: &str) {
    record_crash(kind.to_owned(), detail.to_owned());
}

#[cfg(windows)]
mod platform {
    use super::*;

    #[repr(C)]
    struct ExceptionRecord {
        exception_code: u32,
        exception_flags: u32,
        exception_record: *mut ExceptionRecord,
        exception_address: *mut std::ffi::c_void,
        number_parameters: u32,
    }

    #[repr(C)]
    struct ExceptionPointers {
        exception_record: *mut ExceptionRecord,
        context_record: *mut std::ffi::c_void,
    }

    type UnhandledExceptionFilter =
        Option<unsafe extern "system" fn(*mut ExceptionPointers) -> i32>;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetUnhandledExceptionFilter(
            filter: UnhandledExceptionFilter,
        ) -> UnhandledExceptionFilter;
    }

    static SEH_PATH: OnceLock<Vec<u16>> = OnceLock::new();

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateFileW(
            path: *const u16,
            access: u32,
            sharing: u32,
            security: *const std::ffi::c_void,
            creation: u32,
            attributes: u32,
            template: *mut std::ffi::c_void,
        ) -> *mut std::ffi::c_void;
        fn WriteFile(
            handle: *mut std::ffi::c_void,
            data: *const u8,
            size: u32,
            written: *mut u32,
            overlapped: *mut std::ffi::c_void,
        ) -> i32;
        fn CloseHandle(handle: *mut std::ffi::c_void) -> i32;
    }

    unsafe extern "system" fn seh_filter(info: *mut ExceptionPointers) -> i32 {
        let (Some(path), Some(record)) = (SEH_PATH.get(), unsafe {
            info.as_ref()
                .and_then(|info| info.exception_record.as_ref())
        }) else {
            return 0;
        };
        let mut buf = [0u8; 256];
        let mut remaining = &mut buf[..];
        let _ = writeln!(
            remaining,
            "=== Rusty Plumber Crash Report ===\nkind: windows-seh\ncode: 0x{:08X}\naddress: 0x{:X}\nversion: {}",
            record.exception_code,
            record.exception_address as usize,
            crate::app_version()
        );
        let len = 256 - remaining.len();
        // GENERIC_WRITE, no sharing, CREATE_NEW, FILE_ATTRIBUTE_NORMAL.
        let handle = unsafe {
            CreateFileW(
                path.as_ptr(),
                0x4000_0000,
                0,
                std::ptr::null(),
                1,
                0x80,
                std::ptr::null_mut(),
            )
        };
        if handle as isize != -1 {
            let mut written = 0;
            unsafe {
                WriteFile(
                    handle,
                    buf.as_ptr(),
                    len as u32,
                    &mut written,
                    std::ptr::null_mut(),
                );
                CloseHandle(handle);
            }
        }
        0 // EXCEPTION_CONTINUE_SEARCH
    }

    pub fn install(dir: &Path) {
        use std::os::windows::ffi::OsStrExt;
        if crate::paths::ensure_directory(dir).is_err() {
            return;
        }
        let name = format!("crash-seh-{}-{}.log", std::process::id(), crash_epoch());
        let path = dir.join(name);
        let wide = path.as_os_str().encode_wide().chain([0]).collect();
        if SEH_PATH.set(wide).is_ok() {
            unsafe {
                SetUnhandledExceptionFilter(Some(seh_filter));
            }
        }
    }
}

#[cfg(unix)]
mod platform {
    use super::*;
    use std::{
        ffi::{CString, c_char},
        os::{
            fd::{AsRawFd, FromRawFd, IntoRawFd, OwnedFd},
            unix::ffi::OsStrExt,
        },
    };

    unsafe extern "C" {
        fn rp_crash_dir(parent: i32, name: *const c_char, log_dir: i32) -> i32;
        fn rp_crash_file(dir: i32, name: *const c_char) -> i32;
        fn rp_crash_signals(dir: i32, name: *const c_char);
    }

    fn open_dir(path: &Path) -> io::Result<OwnedFd> {
        use std::path::Component;
        let path = std::path::absolute(path)?;
        let mut parts = path.components().peekable();
        let mut dir: Option<OwnedFd> = None;
        while let Some(component) = parts.next() {
            if !matches!(component, Component::RootDir | Component::Normal(_)) {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            let name = CString::new(component.as_os_str().as_bytes())?;
            let parent = dir.as_ref().map_or(-1, AsRawFd::as_raw_fd);
            let fd = unsafe {
                rp_crash_dir(
                    parent,
                    name.as_ptr(),
                    i32::from(parts.peek().is_none() && parent >= 0),
                )
            };
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            dir = Some(unsafe { OwnedFd::from_raw_fd(fd) });
        }
        dir.ok_or_else(|| io::ErrorKind::InvalidInput.into())
    }

    pub fn create_report(dir: &Path, name: &str) -> io::Result<fs::File> {
        let dir = open_dir(dir)?;
        let name = CString::new(name)?;
        let fd = unsafe { rp_crash_file(dir.as_raw_fd(), name.as_ptr()) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(unsafe { fs::File::from_raw_fd(fd) })
    }

    pub fn install(dir: &Path) {
        if let Ok(dir) = open_dir(dir) {
            let name = CString::new(format!(
                "crash-signal-{}-{}.log",
                std::process::id(),
                crash_epoch()
            ))
            .unwrap();
            // Only installed once. The descriptor and immutable name outlive every handler.
            unsafe {
                rp_crash_signals(dir.into_raw_fd(), name.into_raw());
            }
        }
    }
}

fn crash_epoch() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

pub fn install() {
    if INSTALLED.swap(true, Ordering::SeqCst) {
        return;
    }
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if !IN_HANDLER.swap(true, Ordering::SeqCst) {
            let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
                (*s).to_owned()
            } else if let Some(s) = info.payload().downcast_ref::<String>() {
                s.clone()
            } else {
                "non-string panic payload".to_owned()
            };
            let location = info
                .location()
                .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
                .unwrap_or_else(|| "unknown".into());
            let thread = std::thread::current()
                .name()
                .unwrap_or("unnamed")
                .to_owned();
            let detail = format!("thread={thread} at {location}: {payload}");
            let dir = current_crash_dir();
            let bt = Backtrace::force_capture().to_string();
            let _ = write_crash_report(&dir, "rust-panic", &detail, &bt);
            IN_HANDLER.store(false, Ordering::SeqCst);
        }
        prev(info);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_crash_report_sanitizes_and_prunes_excess() {
        let dir = tempfile::tempdir().unwrap();
        let logs = dir.path().join("logs");
        fs::create_dir_all(&logs).unwrap();
        // Unrelated session log must never be pruned.
        let keep = logs.join("session-20261231.log");
        fs::write(&keep, b"keep-me").unwrap();

        let first = write_crash_report(
            &logs,
            "qt-fatal",
            "plugin failed\x07\x1b[31m\nnext line",
            "frame 0\nframe 1",
        )
        .unwrap();
        let content = fs::read_to_string(&first).unwrap();
        assert!(content.contains("=== Rusty Plumber Crash Report ==="));
        assert!(content.contains("kind: qt-fatal"));
        assert!(content.contains("plugin failed"));
        assert!(!content.contains('\x07'));
        assert!(!content.contains('\x1b'));
        assert!(content.contains("frame 0"));

        for i in 0..25 {
            write_crash_report(&logs, "rust-panic", &format!("crash #{i}"), "bt").unwrap();
        }
        let crash_files: Vec<_> = fs::read_dir(&logs)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| {
                let n = e.file_name().to_string_lossy().into_owned();
                n.starts_with("crash-") && n.ends_with(".log")
            })
            .collect();
        assert_eq!(crash_files.len(), MAX_CRASH_LOGS);
        assert!(keep.is_file());
    }

    #[test]
    fn report_size_is_capped() {
        let dir = tempfile::tempdir().unwrap();
        let huge = "A".repeat(128 * 1024);
        let path = write_crash_report(dir.path(), "rust-panic", &huge, &huge).unwrap();
        let meta = fs::metadata(&path).unwrap();
        assert!(meta.len() <= (MAX_REPORT_BYTES + 64) as u64);
    }

    #[test]
    fn secret_markers_redact_the_entire_detail() {
        for detail in [
            "connection to https://user:test-value@example.org",
            "PASSWORD is test-value",
            "access_\x1b[31mtoken=test-value",
            "-----BEGIN OPENSSH PRIVATE KEY-----\ntest-value\n-----END OPENSSH PRIVATE KEY-----",
            "Authorization: Bearer test-value",
            "ghp_test-value",
        ] {
            assert_eq!(sanitize_text(detail, 128), "[redacted]");
        }
    }

    #[test]
    fn retention_uses_mtime_including_signal_reports() {
        let temp = tempfile::tempdir().unwrap();
        let recent = temp.path().join("crash-000-newest.log");
        let old = temp.path().join("crash-signal-z.log");
        let set_time = |path: &Path, secs| {
            fs::File::create(path)
                .unwrap()
                .set_times(
                    fs::FileTimes::new()
                        .set_modified(UNIX_EPOCH + std::time::Duration::from_secs(secs)),
                )
                .unwrap();
        };
        set_time(recent.as_path(), 50);
        set_time(old.as_path(), 1);
        for i in 0..19 {
            set_time(
                temp.path().join(format!("crash-{i:02}.log")).as_path(),
                10 + i,
            );
        }
        prune_old_crash_logs(temp.path());
        assert!(recent.is_file());
        assert!(!old.exists());
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), MAX_CRASH_LOGS);
    }

    #[cfg(unix)]
    #[test]
    fn crash_reports_and_directory_are_private() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("logs");
        fs::create_dir(&dir).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        let file = write_crash_report(&dir, "qt-fatal", "detail", "").unwrap();
        assert_eq!(
            fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlink_crash_directory() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("outside");
        fs::create_dir(&target).unwrap();
        let linked = dir.path().join("linked-logs");
        symlink(&target, &linked).unwrap();
        assert!(write_crash_report(&linked, "rust-panic", "x", "bt").is_err());
        assert_eq!(fs::read_dir(&target).unwrap().count(), 0);
    }
}
