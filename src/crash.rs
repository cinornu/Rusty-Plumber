use std::{
    backtrace::Backtrace,
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

const MAX_CRASH_LOGS: usize = 20;
const MAX_DETAIL_BYTES: usize = 4096;
const MAX_BACKTRACE_BYTES: usize = 56 * 1024;
const MAX_REPORT_BYTES: usize = 64 * 1024;

static CRASH_DIR: OnceLock<Mutex<PathBuf>> = OnceLock::new();
static INSTALLED: AtomicBool = AtomicBool::new(false);
static IN_HANDLER: AtomicBool = AtomicBool::new(false);
static SEQUENCE: AtomicU64 = AtomicU64::new(1);

#[cfg(unix)]
struct SignalPathCell(std::cell::UnsafeCell<[u8; 512]>);
#[cfg(unix)]
unsafe impl Sync for SignalPathCell {}

#[cfg(unix)]
static SIGNAL_PATH_LOCK: Mutex<()> = Mutex::new(());
#[cfg(unix)]
static SIGNAL_PATH_RAW: SignalPathCell = SignalPathCell(std::cell::UnsafeCell::new([0u8; 512]));
#[cfg(unix)]
static SIGNAL_PATH_LEN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn default_crash_dir() -> PathBuf {
    if let Ok(exe) = std::env::current_exe()
        && let Some(parent) = exe.parent()
    {
        return parent.join("userdata").join("logs");
    }
    std::env::temp_dir().join("rusty-plumber-logs")
}

fn dir_cell() -> &'static Mutex<PathBuf> {
    CRASH_DIR.get_or_init(|| Mutex::new(default_crash_dir()))
}

fn current_crash_dir() -> PathBuf {
    dir_cell()
        .lock()
        .map(|g| g.clone())
        .unwrap_or_else(|_| default_crash_dir())
}

#[cfg(unix)]
fn refresh_signal_path(dir: &Path) {
    let target = dir.join(format!("crash-signal-{}.log", std::process::id()));
    let bytes = target.as_os_str().as_encoded_bytes();
    if bytes.is_empty() || bytes.len() >= 511 || bytes.contains(&0) {
        return;
    }
    if let Ok(_guard) = SIGNAL_PATH_LOCK.lock() {
        SIGNAL_PATH_LEN.store(0, Ordering::Release);
        // SAFETY: Serialized by SIGNAL_PATH_LOCK while SIGNAL_PATH_LEN == 0.
        unsafe {
            let buf = &mut *SIGNAL_PATH_RAW.0.get();
            buf[..bytes.len()].copy_from_slice(bytes);
            buf[bytes.len()] = 0;
        }
        SIGNAL_PATH_LEN.store(bytes.len(), Ordering::Release);
    }
}

pub fn set_log_root(root: &Path) {
    let dir = crate::paths::logs_dir(root);
    if let Ok(mut guard) = dir_cell().lock() {
        *guard = dir.clone();
    }
    #[cfg(unix)]
    refresh_signal_path(&dir);
}

fn sanitize_text(input: &str, max_bytes: usize) -> String {
    let mut out = String::with_capacity(input.len().min(max_bytes));
    for ch in input.chars() {
        let mapped = if ch == '\n' || ch == '\t' || !ch.is_control() {
            ch
        } else {
            ' '
        };
        if out.len() + mapped.len_utf8() > max_bytes {
            break;
        }
        out.push(mapped);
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
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<String> = entries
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
            Some(name)
        })
        .collect();
    if files.len() <= MAX_CRASH_LOGS {
        return;
    }
    files.sort();
    let excess = files.len() - MAX_CRASH_LOGS;
    for old in &files[..excess] {
        let _ = fs::remove_file(dir.join(old));
    }
}

pub(crate) fn write_crash_report(
    dir: &Path,
    kind: &str,
    detail: &str,
    backtrace: &str,
) -> io::Result<PathBuf> {
    crate::paths::ensure_directory(dir)?;
    let epoch = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let (iso, compact) = format_utc_stamp(epoch);
    let pid = std::process::id();
    let seq = SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let path = dir.join(format!("crash-{compact}-{pid}-{seq}.log"));
    crate::paths::check_entry(&path)?;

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
        env!("CARGO_PKG_VERSION"),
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

    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)?;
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

    fn exception_name(code: u32) -> &'static str {
        match code {
            0xC000_0005 => "ACCESS_VIOLATION",
            0xC000_001D => "ILLEGAL_INSTRUCTION",
            0xC000_008C => "ARRAY_BOUNDS_EXCEEDED",
            0xC000_008D => "FLT_DENORMAL_OPERAND",
            0xC000_008E => "FLT_DIVIDE_BY_ZERO",
            0xC000_0094 => "INT_DIVIDE_BY_ZERO",
            0xC000_00FD => "STACK_OVERFLOW",
            0xE06D_7363 => "MSVC_CPP_EXCEPTION",
            _ => "UNKNOWN_EXCEPTION",
        }
    }

    unsafe extern "system" fn seh_filter(info: *mut ExceptionPointers) -> i32 {
        if IN_HANDLER.swap(true, Ordering::SeqCst) {
            return 0; // EXCEPTION_CONTINUE_SEARCH
        }
        let detail = if !info.is_null() {
            let rec = unsafe { (*info).exception_record };
            if !rec.is_null() {
                let code = unsafe { (*rec).exception_code };
                let flags = unsafe { (*rec).exception_flags };
                let addr = unsafe { (*rec).exception_address } as usize;
                format!(
                    "code=0x{code:08X} ({}) flags=0x{flags:08X} address=0x{addr:016X}",
                    exception_name(code)
                )
            } else {
                "null exception record".into()
            }
        } else {
            "null exception pointers".into()
        };
        let dir = current_crash_dir();
        let bt = Backtrace::force_capture().to_string();
        let _ = write_crash_report(&dir, "windows-seh", &detail, &bt);
        IN_HANDLER.store(false, Ordering::SeqCst);
        0 // EXCEPTION_CONTINUE_SEARCH
    }

    pub fn install() {
        unsafe {
            SetUnhandledExceptionFilter(Some(seh_filter));
        }
    }
}

#[cfg(unix)]
mod platform {
    use super::*;

    unsafe extern "C" {
        fn open(path: *const std::ffi::c_char, oflag: i32, ...) -> i32;
        fn write(fd: i32, buf: *const std::ffi::c_void, count: usize) -> isize;
        fn close(fd: i32) -> i32;
        fn raise(sig: i32) -> i32;
        fn signal(sig: i32, handler: usize) -> usize;
    }

    const SIGILL: i32 = 4;
    const SIGABRT: i32 = 6;
    const SIGBUS: i32 = 7;
    const SIGFPE: i32 = 8;
    const SIGSEGV: i32 = 11;
    const SIG_DFL: usize = 0;
    const O_WRONLY: i32 = 1;
    const O_CREAT: i32 = 0o100;
    const O_APPEND: i32 = 0o2000;
    const O_NOFOLLOW: i32 = 0o400000;

    fn signal_label(sig: i32) -> &'static [u8] {
        match sig {
            SIGSEGV => b"SIGSEGV (11)\n",
            SIGABRT => b"SIGABRT (6)\n",
            SIGILL => b"SIGILL (4)\n",
            SIGFPE => b"SIGFPE (8)\n",
            SIGBUS => b"SIGBUS (7)\n",
            _ => b"UNKNOWN_SIGNAL\n",
        }
    }

    extern "C" fn unix_signal_handler(sig: i32) {
        // Strictly async-signal-safe: no heap allocation, no mutexes, no formatting.
        unsafe {
            signal(sig, SIG_DFL);
            if SIGNAL_PATH_LEN.load(Ordering::Acquire) > 0 {
                let fd = open(
                    SIGNAL_PATH_RAW.0.get().cast(),
                    O_WRONLY | O_CREAT | O_APPEND | O_NOFOLLOW,
                    0o600,
                );
                if fd >= 0 {
                    let header = concat!(
                        "=== Rusty Plumber Crash Report ===\nversion: ",
                        env!("CARGO_PKG_VERSION"),
                        "\nkind: unix-signal\nsignal: "
                    )
                    .as_bytes();
                    let _ = write(fd, header.as_ptr().cast(), header.len());
                    let label = signal_label(sig);
                    let _ = write(fd, label.as_ptr().cast(), label.len());
                    let _ = close(fd);
                }
            }
            raise(sig);
        }
    }

    pub fn install() {
        let dir = current_crash_dir();
        let _ = crate::paths::ensure_directory(&dir);
        refresh_signal_path(&dir);
        let handler = unix_signal_handler as *const () as usize;
        unsafe {
            for sig in [SIGSEGV, SIGABRT, SIGILL, SIGFPE, SIGBUS] {
                signal(sig, handler);
            }
        }
    }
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
    platform::install();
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
