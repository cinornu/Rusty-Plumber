use crate::{
    ffi::{self, Entry, FileOp, Panel, Phase, Token},
    session::{Core, Link},
    ssh::Verifier,
};
use russh::{ChannelMsg, client::Handle};
use russh_sftp::{
    client::{Config as SftpConfig, SftpSession, error::Error as SftpError},
    protocol::{FileAttributes, OpenFlags, StatusCode},
};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    pin::Pin,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    task::{Context, Poll, ready},
    time::{Duration, Instant},
};
use tokio::{
    fs,
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf},
    sync::{Notify, watch},
    time::timeout,
};

type Result<T> = std::result::Result<T, &'static str>;
const FAILED: &str = "File access failed. Check the path, permissions and connection.";
const DISCONNECTED: &str = "SFTP connection lost. Refresh to reconnect.";
const COLLISION: &str = "The name is already in use or the file could not be created.";
const CANCELLED: &str = "Transfer canceled";
const LARGE: &str = "Folder listing too large. Open a smaller folder by path.";
const SLOW: &str = "SFTP request timed out. Refresh to check the remote state.";
const LIST_BYTES: usize = 4 * 1024 * 1024;
const LIST_ENTRIES: usize = 10000;
const LIST_TIME: Duration = Duration::from_secs(30);
const TRANSFER_WINDOW: usize = 32;
const COPY_BUFFER_BYTES: usize = 256 * 1024;
const MAX_TRANSFER_DEPTH: usize = 64;
const MAX_TRANSFER_ITEMS: usize = 10_000;
const SKIPPED_SYMLINKS_MSG: &str = "Complete (symlinks skipped)";

struct Meter<R> {
    reader: R,
    remaining: Arc<AtomicUsize>,
}
impl<R: AsyncRead + Unpin> AsyncRead for Meter<R> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        ready!(Pin::new(&mut self.reader).poll_read(cx, buf))?;
        let n = buf.filled().len() - before;
        let budget = self.remaining.load(Ordering::Acquire);
        if budget != usize::MAX {
            if n >= budget {
                self.remaining.store(0, Ordering::Release);
                buf.set_filled(before);
                return Poll::Ready(Err(std::io::Error::other(LARGE)));
            }
            self.remaining.store(budget - n, Ordering::Release);
        }
        Poll::Ready(Ok(()))
    }
}

struct Sftp {
    client: SftpSession,
    remaining: Arc<AtomicUsize>,
}
impl Sftp {
    async fn new(stream: impl AsyncRead + AsyncWrite + Send + Unpin + 'static) -> Result<Self> {
        let remaining = Arc::new(AtomicUsize::new(usize::MAX));
        let (reader, writer) = tokio::io::split(stream);
        let input = Meter {
            reader,
            remaining: remaining.clone(),
        };
        // Files in this session pipeline offset reads (retrying short reads) and
        // writes (draining acknowledgments on shutdown), within negotiated limits.
        let client = SftpSession::new_with_config(
            tokio::io::join(input, writer),
            SftpConfig {
                max_concurrent_reads: TRANSFER_WINDOW,
                max_concurrent_writes: TRANSFER_WINDOW,
                ..SftpConfig::default()
            },
        )
        .await
        .map_err(|_| "SFTP initialization failed")?;
        Ok(Self { client, remaining })
    }
}

async fn request<T>(
    operation: impl Future<Output = std::result::Result<T, SftpError>>,
) -> Result<T> {
    timeout(LIST_TIME, operation)
        .await
        .map_err(|_| SLOW)?
        .map_err(request_error)
}

async fn progress<T>(operation: impl Future<Output = std::io::Result<T>>) -> Result<T> {
    timeout(LIST_TIME, operation)
        .await
        .map_err(|_| SLOW)?
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::TimedOut => SLOW,
            std::io::ErrorKind::BrokenPipe
            | std::io::ErrorKind::ConnectionReset
            | std::io::ErrorKind::ConnectionAborted
            | std::io::ErrorKind::UnexpectedEof
            | std::io::ErrorKind::NotConnected => DISCONNECTED,
            _ => FAILED,
        })
}

fn request_error(error: SftpError) -> &'static str {
    match error {
        SftpError::Timeout => SLOW,
        SftpError::IO(_) | SftpError::UnexpectedPacket | SftpError::UnexpectedBehavior(_) => {
            DISCONNECTED
        }
        SftpError::Status(_) | SftpError::Limited(_) => FAILED,
    }
}

struct Request {
    op: FileOp,
    path: String,
    name: String,
    local: PathBuf,
    items: Vec<String>,
    expected_dirs: Vec<bool>,
    summary: String,
    mutation: Option<(bool, String)>,
}
pub struct Remote {
    pub selected: watch::Sender<bool>,
    pub system: Mutex<ffi::SystemInfo>,
    panel: Mutex<Panel>,
    panel_dirty: AtomicBool,
    pending: Mutex<Option<Request>>,
    wake: Notify,
    stop: Notify,
    stopped: Arc<AtomicBool>,
    cancel: Arc<AtomicBool>,
    committing: AtomicBool,
}
impl Remote {
    fn panel_mut(&self) -> MutexGuard<'_, Panel> {
        let panel = self.panel.lock().unwrap();
        // A reader that consumes the flag waits for this write under the same lock.
        self.panel_dirty.store(true, Ordering::Release);
        panel
    }
}
impl Default for Remote {
    fn default() -> Self {
        Self {
            selected: watch::channel(false).0,
            system: Default::default(),
            panel_dirty: AtomicBool::new(true),
            panel: Mutex::new(Panel {
                busy: true,
                message: "Loading home folder".into(),
                ..Default::default()
            }),
            pending: Default::default(),
            wake: Notify::new(),
            stop: Notify::new(),
            stopped: Arc::new(AtomicBool::new(false)),
            cancel: Arc::new(AtomicBool::new(false)),
            committing: AtomicBool::new(false),
        }
    }
}
impl Remote {
    pub fn shutdown(&self) {
        self.cancel.store(true, Ordering::Release);
        self.stopped.store(true, Ordering::Release);
        self.stop.notify_waiters();
        self.wake.notify_one();
    }
    pub fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }
    pub async fn wait_stopped(&self) {
        let notified = self.stop.notified();
        if self.stopped.load(Ordering::Acquire) {
            return;
        }
        notified.await;
    }
}
fn safe_path_text(name: &str) -> bool {
    !name.is_empty()
        && !name.contains('\\')
        && !name.chars().any(|c| {
            c.is_control() || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}
fn component(name: &str) -> bool {
    safe_path_text(name) && !matches!(name, "." | "..") && !name.contains('/')
}
fn portable(name: &str) -> bool {
    if !component(name)
        || name.contains([':', '*', '?', '"', '<', '>', '|'])
        || name.ends_with([' ', '.'])
    {
        return false;
    }
    let stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    !matches!(
        stem.as_str(),
        "CON" | "NUL" | "PRN" | "AUX" | "CONIN$" | "CONOUT$"
    ) && !["COM", "LPT"].iter().any(|p| {
        stem.strip_prefix(p)
            .is_some_and(|n| n.chars().count() == 1 && "0123456789¹²³".contains(n))
    })
}
fn child(dir: &str, name: &str) -> String {
    format!("{}/{name}", dir.trim_end_matches('/'))
}
fn transfer_summary(names: &[String]) -> String {
    match names.len() {
        0 => String::new(),
        1 => names[0].clone(),
        n => format!("{} (+{})", names[0], n - 1),
    }
}
fn remote_parent(base: &str, rel: &str) -> String {
    match rel.rsplit_once('/') {
        Some((dir, _)) if !dir.is_empty() => child(base, dir),
        _ => base.to_owned(),
    }
}
fn is_local_reparse_or_symlink(meta: &std::fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    false
}
fn verify_local_subtree_path(
    top_root: &Path,
    canonical_top: &Path,
    target: &Path,
    expect_target_dir: bool,
) -> std::io::Result<()> {
    use std::path::Component;
    let root_meta = std::fs::symlink_metadata(top_root)?;
    if is_local_reparse_or_symlink(&root_meta) || !root_meta.is_dir() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Upload root is not a real directory",
        ));
    }
    let rel = target.strip_prefix(top_root).map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Path outside selected upload root",
        )
    })?;
    let comps: Vec<Component<'_>> = rel.components().collect();
    let mut current = top_root.to_path_buf();
    for (idx, comp) in comps.iter().enumerate() {
        let Component::Normal(part) = comp else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Invalid path component in upload subtree",
            ));
        };
        current.push(part);
        let meta = std::fs::symlink_metadata(&current)?;
        if is_local_reparse_or_symlink(&meta) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Symlink or reparse point in upload subtree",
            ));
        }
        let is_last = idx + 1 == comps.len();
        if !is_last || expect_target_dir {
            if !meta.is_dir() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "Expected directory in upload subtree",
                ));
            }
        } else if !meta.is_file() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Expected regular file in upload subtree",
            ));
        }
    }
    let check_dir = if expect_target_dir {
        target
    } else {
        target.parent().ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Upload path has no parent",
            )
        })?
    };
    let canon_dir = std::fs::canonicalize(check_dir)?;
    if !canon_dir.starts_with(canonical_top) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Upload path escaped selected root",
        ));
    }
    Ok(())
}
fn verify_local_download_target(
    dest_root: &Path,
    rel: &str,
    expect_leaf_exists_dir: bool,
) -> Result<(PathBuf, PathBuf)> {
    let root_meta = std::fs::symlink_metadata(dest_root).map_err(|_| FAILED)?;
    if is_local_reparse_or_symlink(&root_meta) || !root_meta.is_dir() {
        return Err(FAILED);
    }
    let parts: Vec<&str> = rel.split('/').collect();
    if parts.is_empty() || parts.iter().any(|part| !portable(part)) {
        return Err(FAILED);
    }
    let mut current = dest_root.to_path_buf();
    for part in &parts[..parts.len() - 1] {
        current.push(part);
        let meta = std::fs::symlink_metadata(&current).map_err(|_| FAILED)?;
        if is_local_reparse_or_symlink(&meta) || !meta.is_dir() {
            return Err(FAILED);
        }
    }
    let parent = current.clone();
    let canon_parent = std::fs::canonicalize(&parent).map_err(|_| FAILED)?;
    if !canon_parent.starts_with(dest_root) {
        return Err(FAILED);
    }
    current.push(parts[parts.len() - 1]);
    if expect_leaf_exists_dir {
        let leaf_meta = std::fs::symlink_metadata(&current).map_err(|_| FAILED)?;
        if is_local_reparse_or_symlink(&leaf_meta) || !leaf_meta.is_dir() {
            return Err(FAILED);
        }
        let canon_leaf = std::fs::canonicalize(&current).map_err(|_| FAILED)?;
        if !canon_leaf.starts_with(dest_root) {
            return Err(FAILED);
        }
    } else {
        match std::fs::symlink_metadata(&current) {
            Ok(_) => return Err(COLLISION),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(FAILED),
        }
    }
    Ok((parent, current))
}
impl Core {
    pub fn panel_changed(&self) -> bool {
        self.link.remote.panel_dirty.swap(false, Ordering::AcqRel)
    }
    pub fn panel(&self, revision: u64) -> Panel {
        if !self.link.sftp_enabled {
            return Panel {
                disabled: true,
                ..Panel::default()
            };
        }
        let p = self.link.remote.panel.lock().unwrap();
        Panel {
            entries: if revision != p.revision {
                p.entries.clone()
            } else {
                vec![]
            },
            path: p.path.clone(),
            revision: p.revision,
            message: p.message.clone(),
            filename: p.filename.clone(),
            busy: p.busy,
            stale: p.stale,
            disabled: false,
            transfer: p.transfer,
            complete: p.complete,
            done: p.done,
            total: p.total,
        }
    }
    pub fn file_action(
        &self,
        id: Token,
        revision: u64,
        op: FileOp,
        name: String,
        local: String,
    ) -> bool {
        if !self.link.sftp_enabled {
            return false;
        }
        let state = self.state();
        if state.id != id || state.phase != Phase::Online {
            return false;
        }
        let r = &self.link.remote;
        let mut p = r.panel_mut();
        if revision != p.revision {
            return false;
        }
        if op == FileOp::Cancel {
            if !p.busy || !p.transfer || r.committing.load(Ordering::Acquire) {
                return false;
            }
            r.cancel.store(true, Ordering::Release);
            return true;
        }
        if p.busy
            || ((p.stale || p.path.is_empty())
                && op != FileOp::Refresh
                && !(op == FileOp::Navigate && name.starts_with('/')))
        {
            return false;
        }
        if op == FileOp::Navigate && !safe_path_text(&name) {
            return false;
        }
        let mutation = if matches!(op, FileOp::Rename | FileOp::Remove) {
            let Some(entry) = p
                .entries
                .iter()
                .find(|e| e.name == name && (e.directory || e.regular))
            else {
                return false;
            };
            if !component(&name)
                || (op == FileOp::Rename
                    && (!component(&local) || p.entries.iter().any(|e| e.name == local)))
            {
                return false;
            }
            Some((entry.directory, local.clone()))
        } else {
            None
        };
        let local = PathBuf::from(local);
        if matches!(op, FileOp::Download | FileOp::Upload) {
            if !local.is_absolute() || !portable(&name) {
                return false;
            }
            if op == FileOp::Upload {
                if local.file_name().and_then(|n| n.to_str()) != Some(name.as_str()) {
                    return false;
                }
                drop(p);
                return self.file_transfer(
                    id,
                    revision,
                    true,
                    vec![local.to_string_lossy().into_owned()],
                    vec![false],
                    String::new(),
                );
            }
            drop(p);
            return self.file_transfer(
                id,
                revision,
                false,
                vec![name],
                Vec::new(),
                local.to_string_lossy().into_owned(),
            );
        }
        if op == FileOp::Enter
            && (!component(&name) || !p.entries.iter().any(|e| e.name == name && e.directory))
        {
            return false;
        }
        p.busy = true;
        p.transfer = false;
        p.complete = false;
        p.done = 0;
        p.total = 0;
        p.filename = String::new();
        p.message = match op {
            FileOp::Rename => "Renaming".into(),
            FileOp::Remove => "Deleting".into(),
            _ if p.path.is_empty() => "Reconnecting to SFTP".into(),
            _ => "Loading folder".into(),
        };
        r.cancel.store(false, Ordering::Release);
        if !p.path.is_empty() || op == FileOp::Navigate {
            *r.pending.lock().unwrap() = Some(Request {
                op,
                path: p.path.clone(),
                name,
                local,
                items: Vec::new(),
                expected_dirs: Vec::new(),
                summary: String::new(),
                mutation,
            });
        }
        r.wake.notify_one();
        ffi::wake();
        true
    }
    pub fn file_transfer(
        &self,
        id: Token,
        revision: u64,
        upload: bool,
        items: Vec<String>,
        expected_dirs: Vec<bool>,
        local_dir: String,
    ) -> bool {
        if !self.link.sftp_enabled {
            return false;
        }
        let state = self.state();
        if state.id != id || state.phase != Phase::Online {
            return false;
        }
        let r = &self.link.remote;
        let mut p = r.panel_mut();
        if revision != p.revision || p.busy || p.stale || p.path.is_empty() {
            return false;
        }
        if items.is_empty() || items.len() > MAX_TRANSFER_ITEMS {
            return false;
        }
        let mut display_names = Vec::with_capacity(items.len());
        let mut resolved_dirs = Vec::with_capacity(items.len());
        let mut seen_exact = HashSet::with_capacity(items.len());
        let mut seen_lower = HashSet::with_capacity(items.len());
        let local_root = if upload {
            if expected_dirs.len() != items.len() {
                return false;
            }
            for item in &items {
                let path = Path::new(item);
                if !path.is_absolute()
                    || item.chars().any(|c| {
                        c.is_control()
                            || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
                    })
                {
                    return false;
                }
                let Some(leaf) = path.file_name().and_then(|n| n.to_str()) else {
                    return false;
                };
                if !portable(leaf) || !seen_exact.insert(leaf.to_owned()) {
                    return false;
                }
                display_names.push(leaf.to_owned());
            }
            resolved_dirs = expected_dirs;
            PathBuf::new()
        } else {
            if !expected_dirs.is_empty() && expected_dirs.len() != items.len() {
                return false;
            }
            let dir = PathBuf::from(&local_dir);
            if !dir.is_absolute() {
                return false;
            }
            for (idx, name) in items.iter().enumerate() {
                if !portable(name) || !seen_lower.insert(name.to_lowercase()) {
                    return false;
                }
                let Some(entry) = p
                    .entries
                    .iter()
                    .find(|e| e.name == *name && (e.regular || e.directory))
                else {
                    return false;
                };
                if !expected_dirs.is_empty() && expected_dirs[idx] != entry.directory {
                    return false;
                }
                display_names.push(name.clone());
                resolved_dirs.push(entry.directory);
            }
            dir
        };
        let summary = transfer_summary(&display_names);
        p.busy = true;
        p.transfer = true;
        p.complete = false;
        p.done = 0;
        p.total = 0;
        p.filename = summary.clone();
        p.message = if upload {
            "Uploading".into()
        } else {
            "Downloading".into()
        };
        r.cancel.store(false, Ordering::Release);
        *r.pending.lock().unwrap() = Some(Request {
            op: if upload {
                FileOp::Upload
            } else {
                FileOp::Download
            },
            path: p.path.clone(),
            name: display_names[0].clone(),
            local: local_root,
            items,
            expected_dirs: resolved_dirs,
            summary,
            mutation: None,
        });
        r.wake.notify_one();
        ffi::wake();
        true
    }
}
async fn listing(s: &Sftp, r: &Remote, path: &str) -> Result<()> {
    list_with_limits(s, r, path, LIST_TIME, LIST_BYTES).await
}

async fn list_with_limits(
    s: &Sftp,
    r: &Remote,
    path: &str,
    duration: Duration,
    bytes: usize,
) -> Result<()> {
    s.remaining.store(bytes + 1, Ordering::Release);
    let result = timeout(duration, async {
        let path = s
            .client
            .canonicalize(path)
            .await
            .map_err(request_error)?
            .into_string()
            .map_err(|_| FAILED)?;
        if !path.starts_with('/') || !safe_path_text(&path) {
            return Err(FAILED);
        }
        let files = s
            .client
            .read_dir(path.as_str())
            .await
            .map_err(request_error)?;
        Ok((path, files))
    })
    .await
    .unwrap_or(Err(SLOW));
    if s.remaining.load(Ordering::Acquire) == 0 {
        return Err(LARGE);
    }
    if matches!(result, Err(SLOW)) {
        s.remaining.store(0, Ordering::Release);
        return Err(SLOW);
    }
    s.remaining.store(usize::MAX, Ordering::Release);
    let (path, files) = result?;
    let mut entries = vec![];
    for (index, item) in files.enumerate() {
        if index >= LIST_ENTRIES {
            s.remaining.store(0, Ordering::Release);
            return Err(LARGE);
        }
        let kind = item.file_type();
        let attrs = item.metadata();
        match item.file_name().into_string() {
            Ok(name) => {
                if !component(&name) {
                    continue;
                }
                entries.push(Entry {
                    name,
                    directory: kind.is_dir(),
                    regular: kind.is_file(),
                    executable: kind.is_file() && attrs.permissions.unwrap_or(0) & 0o111 != 0,
                    size: attrs.len(),
                });
            }
            Err(raw) => {
                // Non-UTF-8 remote names are shown disabled and never eligible for destructive ops (O2-H1).
                let sanitized: String = raw
                    .to_string_lossy()
                    .chars()
                    .map(|c| {
                        if c.is_control()
                            || matches!(
                                c,
                                '/' | '\\' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
                            )
                        {
                            '\u{FFFD}'
                        } else {
                            c
                        }
                    })
                    .collect();
                if sanitized.is_empty() || matches!(sanitized.as_str(), "." | "..") {
                    continue;
                }
                entries.push(Entry {
                    name: format!("{sanitized} [non-UTF-8]"),
                    directory: false,
                    regular: false,
                    executable: false,
                    size: attrs.len(),
                });
            }
        }
    }
    entries.sort_by(|a, b| {
        b.directory
            .cmp(&a.directory)
            .then_with(|| a.name.cmp(&b.name))
    });
    let mut p = r.panel_mut();
    p.path = path;
    p.stale = false;
    p.revision += 1;
    p.entries = entries;
    Ok(())
}
async fn copy_into(
    r: &Remote,
    mut src: impl AsyncRead + Unpin,
    mut dst: impl AsyncWrite + Unpin,
    file_total: u64,
    base_done: u64,
    batch_total: u64,
) -> Result<()> {
    // Batch local I/O and amortize the short tail caused by SFTP write framing.
    // Keep room to detect a growing source without overallocating for small files.
    let mut buf = vec![0; file_total.saturating_add(1).min(COPY_BUFFER_BYTES as u64) as usize];
    let mut done = 0u64;
    {
        let mut panel = r.panel_mut();
        panel.done = base_done;
        panel.total = batch_total;
    }
    ffi::wake();
    let mut last = Instant::now();
    loop {
        if r.cancel.load(Ordering::Acquire) {
            return Err(CANCELLED);
        }
        let n = progress(src.read(&mut buf)).await?;
        if n == 0 {
            break;
        }
        if n as u64 > file_total - done {
            return Err("Source size changed during transfer");
        }
        progress(dst.write_all(&buf[..n])).await?;
        done += n as u64;
        if done == file_total || last.elapsed() >= Duration::from_millis(80) {
            r.panel_mut().done = base_done + done;
            ffi::wake();
            last = Instant::now();
        }
    }
    if done != file_total {
        return Err("Source size changed during transfer");
    }
    progress(dst.flush()).await?;
    if r.cancel.load(Ordering::Acquire) {
        return Err(CANCELLED);
    }
    Ok(())
}

#[cfg(test)]
async fn copy(
    r: &Remote,
    src: impl AsyncRead + Unpin,
    dst: impl AsyncWrite + Unpin,
    total: u64,
) -> Result<()> {
    copy_into(r, src, dst, total, 0, total).await
}

struct DownloadPlan {
    dirs: Vec<String>,
    files: Vec<(String, String, Option<u64>)>,
    total_bytes: u64,
    skipped_symlinks: usize,
}

async fn plan_downloads(s: &Sftp, r: &Remote, req: &Request) -> Result<DownloadPlan> {
    if req.expected_dirs.len() != req.items.len() {
        return Err(FAILED);
    }
    let mut dirs = Vec::new();
    let mut files = Vec::new();
    let mut stack: Vec<(String, String, usize)> = Vec::new();
    let mut total_bytes = 0u64;
    let mut skipped_symlinks = 0usize;

    for (idx, top) in req.items.iter().enumerate() {
        if r.cancel.load(Ordering::Acquire) || r.is_stopped() {
            return Err(CANCELLED);
        }
        let expect_dir = req.expected_dirs[idx];
        let remote = child(&req.path, top);
        let attrs = request(s.client.symlink_metadata(remote.as_str())).await?;
        if attrs.permissions.is_none() {
            return Err(FAILED);
        }
        let kind = attrs.file_type();
        if kind.is_symlink() {
            return Err(FAILED);
        }
        if expect_dir {
            if !kind.is_dir() {
                return Err(FAILED);
            }
            dirs.push(top.clone());
            stack.push((remote, top.clone(), 0));
        } else {
            if !kind.is_file() {
                return Err(FAILED);
            }
            let size = attrs.size.ok_or(FAILED)?;
            total_bytes = total_bytes.checked_add(size).ok_or(LARGE)?;
            files.push((remote, top.clone(), Some(size)));
        }
    }

    while let Some((remote_dir, rel_dir, depth)) = stack.pop() {
        if r.cancel.load(Ordering::Acquire) || r.is_stopped() {
            return Err(CANCELLED);
        }
        if depth >= MAX_TRANSFER_DEPTH {
            return Err(LARGE);
        }
        let dir_attrs = request(s.client.symlink_metadata(remote_dir.as_str())).await?;
        if dir_attrs.permissions.is_none()
            || dir_attrs.file_type().is_symlink()
            || !dir_attrs.file_type().is_dir()
        {
            return Err(FAILED);
        }
        s.remaining.store(LIST_BYTES + 1, Ordering::Release);
        let dir_result = timeout(LIST_TIME, s.client.read_dir(remote_dir.as_str()))
            .await
            .map_err(|_| SLOW)
            .and_then(|res| res.map_err(request_error));
        if s.remaining.load(Ordering::Acquire) == 0 {
            return Err(LARGE);
        }
        if matches!(dir_result, Err(SLOW)) {
            s.remaining.store(0, Ordering::Release);
            return Err(SLOW);
        }
        s.remaining.store(usize::MAX, Ordering::Release);
        let entries = dir_result?;
        let mut children = Vec::new();
        for (index, item) in entries.enumerate() {
            if index >= LIST_ENTRIES {
                return Err(LARGE);
            }
            let name = item.file_name().into_string().map_err(|_| FAILED)?;
            if matches!(name.as_str(), "." | "..") {
                continue;
            }
            let attrs = item.metadata();
            children.push((
                name,
                attrs.permissions.is_some(),
                attrs.file_type(),
                attrs.size,
            ));
        }
        children.sort_by(|a, b| a.0.cmp(&b.0));
        let mut seen_lower = HashSet::with_capacity(children.len());
        for (name, has_type, mut kind, mut size) in children {
            if r.cancel.load(Ordering::Acquire) || r.is_stopped() {
                return Err(CANCELLED);
            }
            if name.is_empty() || name.contains('/') {
                return Err(FAILED);
            }
            let child_remote = child(&remote_dir, &name);
            if !has_type || (kind.is_file() && size.is_none()) {
                let meta = request(s.client.symlink_metadata(child_remote.as_str())).await?;
                if !has_type {
                    if meta.permissions.is_none() {
                        return Err(FAILED);
                    }
                    kind = meta.file_type();
                }
                if size.is_none() {
                    size = meta.size;
                }
            }
            if kind.is_symlink() {
                skipped_symlinks += 1;
                continue;
            }
            if !kind.is_file() && !kind.is_dir() {
                return Err(FAILED);
            }
            if !portable(&name) {
                return Err(FAILED);
            }
            if !seen_lower.insert(name.to_lowercase()) {
                return Err(COLLISION);
            }
            if dirs.len() + files.len() >= MAX_TRANSFER_ITEMS {
                return Err(LARGE);
            }
            let child_rel = format!("{rel_dir}/{name}");
            if kind.is_dir() {
                dirs.push(child_rel.clone());
                stack.push((child_remote, child_rel, depth + 1));
            } else {
                if let Some(sz) = size {
                    total_bytes = total_bytes.checked_add(sz).ok_or(LARGE)?;
                }
                files.push((child_remote, child_rel, size));
            }
        }
    }

    Ok(DownloadPlan {
        dirs,
        files,
        total_bytes,
        skipped_symlinks,
    })
}

async fn download_batch(s: &Sftp, r: &Remote, req: &Request) -> Result<usize> {
    let dest_root = fs::canonicalize(&req.local).await.map_err(|_| FAILED)?;
    let dest_root_meta = std::fs::symlink_metadata(&dest_root).map_err(|_| FAILED)?;
    if is_local_reparse_or_symlink(&dest_root_meta) || !dest_root_meta.is_dir() {
        return Err(FAILED);
    }
    for top in &req.items {
        if r.cancel.load(Ordering::Acquire) || r.is_stopped() {
            return Err(CANCELLED);
        }
        match std::fs::symlink_metadata(dest_root.join(top)) {
            Ok(_) => return Err(COLLISION),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(FAILED),
        }
    }
    let plan = plan_downloads(s, r, req).await?;
    {
        let mut panel = r.panel_mut();
        panel.done = 0;
        panel.total = plan.total_bytes;
    }
    ffi::wake();

    for rel_dir in &plan.dirs {
        if r.cancel.load(Ordering::Acquire) || r.is_stopped() {
            return Err(CANCELLED);
        }
        let (_, local_dir) = verify_local_download_target(&dest_root, rel_dir, false)?;
        fs::create_dir(&local_dir).await.map_err(|e| {
            if e.kind() == std::io::ErrorKind::AlreadyExists {
                COLLISION
            } else {
                FAILED
            }
        })?;
        verify_local_download_target(&dest_root, rel_dir, true)?;
    }

    let multi = plan.files.len() > 1 || !plan.dirs.is_empty();
    let mut cumulative_done = 0u64;
    let file_count = plan.files.len();
    for (idx, (remote, rel, expected_size)) in plan.files.into_iter().enumerate() {
        if r.cancel.load(Ordering::Acquire) || r.is_stopped() {
            return Err(CANCELLED);
        }
        if multi {
            r.panel_mut().filename = format!("({}/{}) {rel}", idx + 1, file_count);
            ffi::wake();
        }
        let attrs = request(s.client.symlink_metadata(remote.as_str())).await?;
        if attrs.permissions.is_none()
            || attrs.file_type().is_symlink()
            || !attrs.file_type().is_file()
        {
            return Err(FAILED);
        }
        let size = attrs.size.ok_or(FAILED)?;
        if let Some(expected) = expected_size
            && size != expected
        {
            return Err("Source size changed during transfer");
        }
        let src = request(s.client.open(remote.as_str())).await?;
        let (parent_dir, dest) = verify_local_download_target(&dest_root, &rel, false)?;
        let (file, tmp) = tempfile::NamedTempFile::new_in(&parent_dir)
            .map_err(|_| FAILED)?
            .into_parts();
        let mut output = fs::File::from_std(file);
        copy_into(r, src, &mut output, size, cumulative_done, plan.total_bytes).await?;
        output.sync_all().await.map_err(|_| FAILED)?;
        drop(output);
        {
            let _guard = r.panel.lock().unwrap();
            if r.cancel.load(Ordering::Acquire) || r.is_stopped() {
                return Err(CANCELLED);
            }
            r.committing.store(true, Ordering::Release);
        }
        let persisted = verify_local_download_target(&dest_root, &rel, false)
            .and_then(|_| tmp.persist_noclobber(&dest).map_err(|_| COLLISION));
        if persisted.is_err() || idx + 1 < file_count {
            r.committing.store(false, Ordering::Release);
        }
        persisted?;
        cumulative_done += size;
    }
    if file_count == 0 && !plan.dirs.is_empty() {
        let _guard = r.panel.lock().unwrap();
        if r.cancel.load(Ordering::Acquire) || r.is_stopped() {
            return Err(CANCELLED);
        }
        r.committing.store(true, Ordering::Release);
    }

    {
        let mut panel = r.panel_mut();
        panel.filename = req.summary.clone();
        panel.done = plan.total_bytes;
    }
    Ok(plan.skipped_symlinks)
}

struct UploadPlan {
    top_names: Vec<String>,
    dirs: Vec<String>,
    files: Vec<(Option<(PathBuf, PathBuf)>, PathBuf, String, u64)>,
    total_bytes: u64,
    skipped_symlinks: usize,
}

fn collect_local_uploads(
    sources: &[(PathBuf, bool)],
    cancel: &AtomicBool,
    stopped: &AtomicBool,
) -> Result<UploadPlan> {
    let mut top_names = Vec::with_capacity(sources.len());
    let mut dirs = Vec::new();
    let mut files = Vec::new();
    let mut stack: Vec<(PathBuf, PathBuf, PathBuf, String, usize)> = Vec::new();
    let mut total_bytes = 0u64;
    let mut skipped_symlinks = 0usize;

    for (src, expect_dir) in sources {
        if cancel.load(Ordering::Acquire) || stopped.load(Ordering::Acquire) {
            return Err(CANCELLED);
        }
        crate::paths::check_entry(src).map_err(|_| FAILED)?;
        let meta = std::fs::symlink_metadata(src).map_err(|_| FAILED)?;
        if is_local_reparse_or_symlink(&meta) {
            return Err(FAILED);
        }
        let top_name = src
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or(FAILED)?
            .to_owned();
        if !portable(&top_name) {
            return Err(FAILED);
        }
        top_names.push(top_name.clone());
        if *expect_dir {
            if !meta.is_dir() {
                return Err(FAILED);
            }
            let canonical_top = std::fs::canonicalize(src).map_err(|_| FAILED)?;
            dirs.push(top_name.clone());
            stack.push((src.clone(), canonical_top, src.clone(), top_name, 0));
        } else {
            if !meta.is_file() {
                return Err(FAILED);
            }
            total_bytes = total_bytes.checked_add(meta.len()).ok_or(LARGE)?;
            files.push((None, src.clone(), top_name, meta.len()));
        }
    }

    while let Some((top_root, canonical_top, dir_path, rel_dir, depth)) = stack.pop() {
        if cancel.load(Ordering::Acquire) || stopped.load(Ordering::Acquire) {
            return Err(CANCELLED);
        }
        if depth >= MAX_TRANSFER_DEPTH {
            return Err(LARGE);
        }
        verify_local_subtree_path(&top_root, &canonical_top, &dir_path, true)
            .map_err(|_| FAILED)?;
        let mut children = Vec::new();
        for (index, entry) in std::fs::read_dir(&dir_path)
            .map_err(|_| FAILED)?
            .enumerate()
        {
            if cancel.load(Ordering::Acquire) || stopped.load(Ordering::Acquire) {
                return Err(CANCELLED);
            }
            if index >= LIST_ENTRIES {
                return Err(LARGE);
            }
            let entry = entry.map_err(|_| FAILED)?;
            children.push(entry);
        }
        children.sort_by_key(|e| e.file_name());
        for entry in children {
            if cancel.load(Ordering::Acquire) || stopped.load(Ordering::Acquire) {
                return Err(CANCELLED);
            }
            let child_path = entry.path();
            let child_meta = std::fs::symlink_metadata(&child_path).map_err(|_| FAILED)?;
            if is_local_reparse_or_symlink(&child_meta) {
                skipped_symlinks += 1;
                continue;
            }
            if !child_meta.is_file() && !child_meta.is_dir() {
                return Err(FAILED);
            }
            let name = entry.file_name().into_string().map_err(|_| FAILED)?;
            if !portable(&name) {
                return Err(FAILED);
            }
            if dirs.len() + files.len() >= MAX_TRANSFER_ITEMS {
                return Err(LARGE);
            }
            let child_rel = format!("{rel_dir}/{name}");
            if child_meta.is_dir() {
                dirs.push(child_rel.clone());
                stack.push((
                    top_root.clone(),
                    canonical_top.clone(),
                    child_path,
                    child_rel,
                    depth + 1,
                ));
            } else {
                total_bytes = total_bytes.checked_add(child_meta.len()).ok_or(LARGE)?;
                files.push((
                    Some((top_root.clone(), canonical_top.clone())),
                    child_path,
                    child_rel,
                    child_meta.len(),
                ));
            }
        }
    }

    Ok(UploadPlan {
        top_names,
        dirs,
        files,
        total_bytes,
        skipped_symlinks,
    })
}

fn open_upload_file_nofollow(
    root_ctx: Option<(&Path, &Path)>,
    path: &Path,
) -> std::io::Result<(std::fs::File, u64)> {
    if let Some((top_root, canonical_top)) = root_ctx {
        verify_local_subtree_path(top_root, canonical_top, path, false)?;
    } else {
        crate::paths::check_entry(path)?;
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(all(
        unix,
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "x86")
    ))]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(0o400000); // O_NOFOLLOW
    }
    #[cfg(all(unix, target_os = "linux", target_arch = "aarch64"))]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(0o100000); // O_NOFOLLOW
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(0x0100); // O_NOFOLLOW
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        opts.custom_flags(0x0020_0000); // FILE_FLAG_OPEN_REPARSE_POINT
    }
    let file = opts.open(path)?;
    let meta = file.metadata()?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Reparse point upload rejected",
            ));
        }
    }
    if !meta.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Upload source is not a regular file",
        ));
    }
    if let Some((top_root, canonical_top)) = root_ctx {
        #[cfg(target_os = "linux")]
        {
            use std::os::fd::AsRawFd;
            let opened = std::fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd()))?;
            if !opened.starts_with(canonical_top) {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "Opened upload file escaped selected root",
                ));
            }
        }
        verify_local_subtree_path(top_root, canonical_top, path, false)?;
    }
    Ok((file, meta.len()))
}

async fn upload_batch(
    s: &SftpSession,
    r: &Remote,
    req: &Request,
    mutated: &mut bool,
) -> Result<usize> {
    if req.expected_dirs.len() != req.items.len() {
        return Err(FAILED);
    }
    let sources: Vec<(PathBuf, bool)> = req
        .items
        .iter()
        .zip(req.expected_dirs.iter().copied())
        .map(|(p, is_dir)| (PathBuf::from(p), is_dir))
        .collect();
    let cancel = r.cancel.clone();
    let stopped = r.stopped.clone();
    let plan =
        tokio::task::spawn_blocking(move || collect_local_uploads(&sources, &cancel, &stopped))
            .await
            .map_err(|_| FAILED)??;
    if r.cancel.load(Ordering::Acquire) || r.is_stopped() {
        return Err(CANCELLED);
    }
    for top in &plan.top_names {
        if r.cancel.load(Ordering::Acquire) || r.is_stopped() {
            return Err(CANCELLED);
        }
        require_absent(s, &child(&req.path, top)).await?;
    }
    {
        let mut panel = r.panel_mut();
        panel.done = 0;
        panel.total = plan.total_bytes;
    }
    ffi::wake();

    for rel_dir in &plan.dirs {
        if r.cancel.load(Ordering::Acquire) || r.is_stopped() {
            return Err(CANCELLED);
        }
        let remote_dir = child(&req.path, rel_dir);
        request(s.create_dir(remote_dir.as_str())).await?;
        *mutated = true;
    }

    let multi = plan.files.len() > 1 || !plan.dirs.is_empty();
    let file_count = plan.files.len();
    let mut cumulative_done = 0u64;
    for (idx, (root_ctx, local, rel, expected_size)) in plan.files.into_iter().enumerate() {
        if r.cancel.load(Ordering::Acquire) || r.is_stopped() {
            return Err(CANCELLED);
        }
        if multi {
            r.panel_mut().filename = format!("({}/{}) {rel}", idx + 1, file_count);
            ffi::wake();
        }
        let (std_file, size) = tokio::task::spawn_blocking(move || {
            let ctx = root_ctx
                .as_ref()
                .map(|(top, canon)| (top.as_path(), canon.as_path()));
            open_upload_file_nofollow(ctx, &local)
        })
        .await
        .map_err(|_| FAILED)?
        .map_err(|_| FAILED)?;
        if size != expected_size {
            return Err("Source size changed during transfer");
        }
        let file = fs::File::from_std(std_file);
        let target = child(&req.path, &rel);
        require_absent(s, &target).await?;
        let parent_dir = remote_parent(&req.path, &rel);
        let tmp = child(
            &parent_dir,
            &format!(".rp-{:032x}.part", rand::random::<u128>()),
        );
        let mut out = request(s.open_with_flags_and_attributes(
            tmp.as_str(),
            OpenFlags::CREATE | OpenFlags::EXCLUDE | OpenFlags::WRITE,
            FileAttributes {
                permissions: Some(0o600),
                ..Default::default()
            },
        ))
        .await?;
        let result = tokio::select! {
            biased;
            _ = r.wait_stopped() => Err(CANCELLED),
            res = async {
                copy_into(r, file, &mut out, size, cumulative_done, plan.total_bytes).await?;
                progress(out.shutdown()).await?;
                {
                    let _guard = r.panel.lock().unwrap();
                    if r.cancel.load(Ordering::Acquire) || r.is_stopped() {
                        return Err(CANCELLED);
                    }
                    r.committing.store(true, Ordering::Release);
                }
                require_absent(s, &target).await?;
                request(s.rename(tmp.as_str(), target.as_str()))
                    .await
                    .map_err(|e| if e == SLOW { SLOW } else { COLLISION })
            } => res,
        };
        if result.is_err() || idx + 1 < file_count {
            r.committing.store(false, Ordering::Release);
        }
        if result.is_err() {
            drop(out);
            let _ = timeout(Duration::from_secs(2), s.remove_file(tmp)).await;
            return result.map(|_| 0);
        }
        *mutated = true;
        cumulative_done += size;
    }
    if file_count == 0 && !plan.dirs.is_empty() {
        let _guard = r.panel.lock().unwrap();
        if r.cancel.load(Ordering::Acquire) || r.is_stopped() {
            return Err(CANCELLED);
        }
        r.committing.store(true, Ordering::Release);
    }

    {
        let mut panel = r.panel_mut();
        panel.filename = req.summary.clone();
        panel.done = plan.total_bytes;
    }
    Ok(plan.skipped_symlinks)
}
async fn navigate(s: &Sftp, r: &Remote, base: &str, input: &str) -> Result<()> {
    let mut path = if input.starts_with('/') {
        "/".to_owned()
    } else {
        base.to_owned()
    };
    if input.len() > 4096 {
        return Err(FAILED);
    }
    let deadline = tokio::time::Instant::now() + LIST_TIME;
    for part in input.split('/') {
        match part {
            "" | "." => continue,
            ".." => {
                path.truncate(path.rfind('/').unwrap_or(0).max(1));
            }
            _ => {
                path = child(&path, part);
                let attrs =
                    tokio::time::timeout_at(deadline, s.client.symlink_metadata(path.as_str()))
                        .await
                        .map_err(|_| SLOW)?
                        .map_err(request_error)?;
                if !attrs.file_type().is_dir() {
                    return Err(FAILED);
                }
            }
        }
    }
    list_with_limits(
        s,
        r,
        &path,
        deadline.saturating_duration_since(tokio::time::Instant::now()),
        LIST_BYTES,
    )
    .await
}
async fn require_absent(s: &SftpSession, target: &str) -> Result<()> {
    match timeout(LIST_TIME, s.symlink_metadata(target))
        .await
        .map_err(|_| SLOW)?
    {
        Err(SftpError::Status(e)) if e.status_code == StatusCode::NoSuchFile => Ok(()),
        Ok(_) => Err(COLLISION),
        Err(e) => Err(request_error(e)),
    }
}
async fn mutate(s: &Sftp, r: &Remote, req: &Request, target: &str) -> Result<()> {
    let (directory, new_name) = req.mutation.as_ref().ok_or(FAILED)?;
    if !component(&req.name)
        || s.client
            .canonicalize(req.path.as_str())
            .await
            .map_err(request_error)?
            .into_string()
            .map_err(|_| FAILED)?
            != req.path
    {
        return Err(FAILED);
    }
    let kind = s
        .client
        .symlink_metadata(target)
        .await
        .map_err(request_error)?
        .file_type();
    if (*directory && !kind.is_dir()) || (!*directory && !kind.is_file()) {
        return Err(FAILED);
    }
    if req.op == FileOp::Rename {
        if !component(new_name) {
            return Err(FAILED);
        }
        let dest = child(&req.path, new_name);
        require_absent(&s.client, &dest).await?;
        s.client
            .rename(target, dest.as_str())
            .await
            .map_err(request_error)?;
    } else if *directory {
        s.client
            .remove_dir(target)
            .await
            .map_err(|error| match error {
                SftpError::Timeout => SLOW,
                _ => "Cannot delete folder. Check that it is empty and writable.",
            })?;
    } else {
        s.client.remove_file(target).await.map_err(request_error)?;
    }
    if listing(s, r, &req.path).await.is_err() {
        let mut p = r.panel_mut();
        p.entries.clear();
        p.revision += 1;
        return Err("Change applied. Refresh the folder to see it.");
    }
    Ok(())
}
async fn execute(s: &Sftp, r: &Remote, req: Request) -> Result<usize> {
    let target = child(&req.path, &req.name);
    match req.op {
        FileOp::Remove | FileOp::Rename => timeout(LIST_TIME, mutate(s, r, &req, &target))
            .await
            .unwrap_or(Err(SLOW))
            .map(|_| 0),
        FileOp::Download => download_batch(s, r, &req).await,
        FileOp::Upload => {
            let mut mutated = false;
            match upload_batch(&s.client, r, &req, &mut mutated).await {
                Ok(skipped) => {
                    listing(s, r, &req.path)
                        .await
                        .map_err(|_| "Upload complete · Could not refresh folder")?;
                    Ok(skipped)
                }
                Err(err) => {
                    r.committing.store(false, Ordering::Release);
                    if mutated && err != SLOW && err != DISCONNECTED {
                        let refreshed = !r.is_stopped() && listing(s, r, &req.path).await.is_ok();
                        if !refreshed {
                            let mut p = r.panel_mut();
                            if !p.path.is_empty() && !p.stale {
                                p.revision += 1;
                            }
                            p.stale = true;
                        }
                    }
                    Err(err)
                }
            }
        }
        FileOp::Enter | FileOp::Navigate => navigate(s, r, &req.path, &req.name).await.map(|_| 0),
        FileOp::Home => listing(s, r, ".").await.map(|_| 0),
        FileOp::Parent => listing(s, r, &child(&req.path, "..")).await.map(|_| 0),
        FileOp::Refresh => listing(s, r, &req.path).await.map(|_| 0),
        _ => Err(FAILED),
    }
}
async fn connect(session: &Handle<Verifier>) -> Result<Sftp> {
    let mut ch = session
        .channel_open_session()
        .await
        .map_err(|_| "Could not open an SSH channel for SFTP")?;
    ch.request_subsystem(true, "sftp")
        .await
        .map_err(|_| "Could not send SFTP request")?;
    loop {
        match ch.wait().await {
            Some(ChannelMsg::Success) => break,
            Some(ChannelMsg::WindowAdjusted { .. } | ChannelMsg::ExtendedData { .. }) => continue,
            Some(ChannelMsg::Failure) => return Err("The server refused the SFTP request"),
            Some(ChannelMsg::Close | ChannelMsg::Eof) | None => {
                return Err("Channel closed before SFTP was approved");
            }
            _ => return Err("Unexpected response while requesting SFTP"),
        }
    }
    Sftp::new(ch.into_stream()).await
}
fn finish(link: &Link, outcome: Result<usize>) {
    let mut p = link.remote.panel_mut();
    link.remote.committing.store(false, Ordering::Release);
    p.busy = false;
    p.complete = outcome.is_ok() && p.transfer;
    p.message = match outcome {
        Err(reason) => reason.into(),
        Ok(skipped) if p.transfer && skipped > 0 => SKIPPED_SYMLINKS_MSG.into(),
        Ok(_) if p.transfer => "Complete".into(),
        Ok(_) => String::new(),
    };
    drop(p);
    #[cfg(test)]
    link.changed.notify_one();
    ffi::wake()
}
pub async fn run(session: &Handle<Verifier>, link: &Link) {
    let r = &link.remote;
    let mut connection = None;
    loop {
        if r.is_stopped() {
            break;
        }
        let req = r.pending.lock().unwrap().take();
        let outcome = async {
            if connection.is_none() {
                connection = Some(
                    timeout(Duration::from_secs(12), connect(session))
                        .await
                        .map_err(|_| "SFTP connection timed out")??,
                );
            }
            let s = connection.as_ref().unwrap();
            match req {
                Some(req) => execute(s, r, req).await,
                None => listing(s, r, ".")
                    .await
                    .map(|_| 0)
                    .map_err(|reason| match reason {
                        FAILED => {
                            "Cannot list the SFTP home folder. Check the path and permissions."
                        }
                        _ => reason,
                    }),
            }
        }
        .await;
        if connection
            .as_ref()
            .is_some_and(|s| s.remaining.load(Ordering::Acquire) == 0)
            || outcome == Err(SLOW)
            || outcome == Err(DISCONNECTED)
            || (outcome.is_err() && r.panel.lock().unwrap().path.is_empty())
        {
            connection = None;
            let mut panel = r.panel_mut();
            if !panel.path.is_empty() && !panel.stale {
                panel.revision += 1;
            }
            panel.stale = true;
        }
        finish(link, outcome);
        if r.is_stopped() {
            break;
        }
        tokio::select! {
            biased;
            _ = r.wait_stopped() => break,
            _ = r.wake.notified() => {}
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names() {
        for bad in [
            "", "..", "a/b", "..\\x", "CON.txt", "a:stream", "Lpt2", "foo.", "x ",
        ] {
            assert!(!portable(bad))
        }
        assert!(portable("자료 이름.txt"));
        for bad in ["", "a\\b", "a\n", "a\0", "/a/\u{202e}b"] {
            assert!(!safe_path_text(bad));
        }
        assert!(!safe_path_text("/a/\u{202e}b"));
        assert!(safe_path_text("../한글 폴더/"));
    }
    #[test]
    fn cancel_is_rejected_once_upload_enters_commit_phase() {
        let core = crate::session::new_core(String::new());
        let id = core.state().id;
        core.link.publish(Phase::Online, String::new(), None);
        {
            let mut p = core.link.remote.panel_mut();
            p.path = "/example".into();
            p.revision = 7;
            p.busy = true;
            p.transfer = true;
        }
        assert!(core.file_action(id, 7, FileOp::Cancel, String::new(), String::new()));
        core.link.remote.cancel.store(false, Ordering::Release);
        core.link.remote.committing.store(true, Ordering::Release);
        assert!(!core.file_action(id, 7, FileOp::Cancel, String::new(), String::new()));
        assert!(!core.link.remote.cancel.load(Ordering::Acquire));
    }
    #[test]
    fn mutation_requires_current_listing_and_one_component() {
        let core = crate::session::new_core(String::new());
        let id = core.state().id;
        core.link.publish(Phase::Online, String::new(), None);
        *core.link.remote.panel_mut() = Panel {
            path: "/example".into(),
            revision: 42,
            entries: vec![Entry {
                name: "name".into(),
                regular: true,
                ..Default::default()
            }],
            ..Default::default()
        };
        let rename = |token, rev, dest: &str| {
            core.file_action(token, rev, FileOp::Rename, "name".into(), dest.into())
        };
        assert!(!rename(Token { attempt: 9, ..id }, 42, "ok"));
        assert!(!rename(id, 41, "ok"));
        for invalid in ["", "name", "../bad", "/bad", ".", "..", "x\ny"] {
            assert!(!rename(id, 42, invalid));
        }
        assert!(!core.file_action(id, 42, FileOp::Remove, "missing".into(), String::new()));
        assert!(rename(id, 42, "new"));
        assert!(!core.file_action(id, 42, FileOp::Remove, "name".into(), String::new()));
    }
    #[test]
    fn panel_change_is_consumed_and_rearmed() {
        let core = crate::session::new_core(String::new());
        assert!(core.panel_changed());
        assert!(!core.panel_changed());
        core.link.remote.panel_mut().message = "Panel changed".into();
        assert!(core.panel_changed());
        assert!(!core.panel_changed());
    }
    #[test]
    fn transfer_pins_path_and_attempt() {
        let core = crate::session::new_core(String::new());
        let dir = tempfile::tempdir().unwrap();
        let id = core.state().id;
        let remote = &core.link.remote;
        core.link.publish(Phase::Online, String::new(), None);
        *remote.panel_mut() = Panel {
            revision: 3,
            path: "/home/demo".into(),
            ..Default::default()
        };
        let upload = |token, rev| {
            core.file_action(
                token,
                rev,
                FileOp::Upload,
                "f".into(),
                dir.path().join("f").to_string_lossy().into_owned(),
            )
        };
        assert!(!upload(Token { attempt: 9, ..id }, 3));
        assert!(!upload(id, 2));
        let go = |token, rev| {
            core.file_action(token, rev, FileOp::Navigate, "/tmp".into(), String::new())
        };
        assert!(!go(Token { attempt: 9, ..id }, 3));
        assert!(!go(id, 2));
        assert!(upload(id, 3));
        assert!(!go(id, 3));
        core.set_active(false);
        assert!(!upload(id, 3));
        assert_eq!(
            remote.pending.lock().unwrap().as_ref().unwrap().path,
            "/home/demo"
        );
        assert!(core.file_action(id, 3, FileOp::Cancel, String::new(), String::new()));
        assert!(remote.cancel.load(Ordering::Acquire));
    }
    #[tokio::test]
    async fn folder_limits_keep_the_last_complete_listing() {
        use russh_sftp::{
            protocol::{File, Handle, Name, SftpHandle, SftpString},
            server,
        };
        struct Directory(Option<usize>);
        impl server::Handler for Directory {
            type Error = StatusCode;
            fn unimplemented(&self) -> StatusCode {
                StatusCode::OpUnsupported
            }
            async fn realpath(
                &mut self,
                id: u32,
                _: SftpString,
            ) -> std::result::Result<Name, StatusCode> {
                Ok(Name {
                    id,
                    files: vec![File::dummy("/new")],
                })
            }
            async fn opendir(
                &mut self,
                id: u32,
                path: SftpString,
            ) -> std::result::Result<Handle, StatusCode> {
                Ok(Handle {
                    id,
                    handle: path.into_bytes().into(),
                })
            }
            async fn readdir(
                &mut self,
                id: u32,
                _: SftpHandle,
            ) -> std::result::Result<Name, StatusCode> {
                let Some(n) = self.0 else {
                    return std::future::pending().await;
                };
                if n == 0 {
                    return Err(StatusCode::Eof);
                }
                let count = n.min(100);
                self.0 = Some(n - count);
                Ok(Name {
                    id,
                    files: (0..count)
                        .map(|i| File::dummy(format!("entry-{}", n - i)))
                        .collect(),
                })
            }
            async fn close(
                &mut self,
                _: u32,
                _: SftpHandle,
            ) -> std::result::Result<russh_sftp::protocol::Status, StatusCode> {
                Err(StatusCode::Ok)
            }
        }
        let r = Remote::default();
        for (count, remaining, expected) in [
            (Some(120), LIST_BYTES, Ok(())),
            (Some(usize::MAX), 4096, Err(LARGE)),
            (Some(LIST_ENTRIES + 1), LIST_BYTES, Err(LARGE)),
            (None, LIST_BYTES, Err(SLOW)),
        ] {
            let (client, server) = tokio::io::duplex(32768);
            server::run(server, Directory(count)).await;
            let s = Sftp::new(client).await.unwrap();
            let limit = if count.is_none() {
                Duration::from_millis(40)
            } else {
                Duration::from_secs(3)
            };
            assert_eq!(
                list_with_limits(&s, &r, ".", limit, remaining).await,
                expected
            );
            let p = r.panel.lock().unwrap();
            assert_eq!((p.revision, p.entries.len()), (1, 120));
            assert_eq!(p.path, "/new");
        }
    }

    #[test]
    fn stale_listing_only_allows_refresh_or_absolute_navigation() {
        let core = crate::session::new_core(String::new());
        let id = core.state().id;
        core.link.publish(Phase::Online, String::new(), None);
        let r = &core.link.remote;
        *r.panel_mut() = Panel {
            stale: true,
            path: "/old".into(),
            entries: vec![Entry {
                name: "file".into(),
                regular: true,
                ..Default::default()
            }],
            ..Default::default()
        };
        let ask = |op, name: &str| core.file_action(id, 0, op, name.into(), String::new());
        assert!(!ask(FileOp::Remove, "file"));
        assert!(!ask(FileOp::Navigate, "relative"));
        r.panel.lock().unwrap().path.clear();
        assert!(ask(FileOp::Navigate, "/small"));
        assert_eq!(r.pending.lock().unwrap().as_ref().unwrap().name, "/small");
    }

    #[tokio::test]
    async fn count_and_cancel() {
        let r = Remote::default();
        let data = vec![1u8; COPY_BUFFER_BYTES + 70000];
        let mut out = vec![];
        copy(&r, &data[..], &mut out, data.len() as u64)
            .await
            .unwrap();
        assert_eq!(out, data);
        assert_eq!(r.panel.lock().unwrap().done, data.len() as u64);
        // Zero-byte expected total still detects a growing source.
        let mut empty_out = vec![];
        assert_eq!(
            copy(&r, &b"x"[..], &mut empty_out, 0).await,
            Err("Source size changed during transfer")
        );
        r.cancel.store(true, Ordering::Relaxed);
        assert_eq!(
            copy(&r, &data[..], &mut out, data.len() as u64).await,
            Err(CANCELLED)
        );
    }

    #[test]
    fn batch_and_folder_validation_and_plan() {
        let dir = tempfile::tempdir().unwrap();
        let nested = dir.path().join("proj/sub");
        let empty = dir.path().join("proj/empty");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::create_dir_all(&empty).unwrap();
        let a = dir.path().join("proj/a.txt");
        let b = nested.join("b.bin");
        let solo = dir.path().join("solo.txt");
        std::fs::write(&a, b"hello").unwrap();
        std::fs::write(&b, b"world123").unwrap();
        std::fs::write(&solo, b"xy").unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&solo, nested.join("skip-link")).unwrap();
            std::os::unix::fs::symlink(&solo, dir.path().join("top-link")).unwrap();
        }
        let cancel = AtomicBool::new(false);
        let stopped = AtomicBool::new(false);
        let plan = collect_local_uploads(
            &[(dir.path().join("proj"), true), (solo.clone(), false)],
            &cancel,
            &stopped,
        )
        .unwrap();
        assert_eq!(plan.top_names, vec!["proj", "solo.txt"]);
        assert_eq!(plan.dirs, vec!["proj", "proj/empty", "proj/sub"]);
        assert_eq!(plan.files.len(), 3);
        assert_eq!(plan.total_bytes, 15);
        // P1-3: pinned file/dir kind mismatch must fail.
        assert_eq!(
            collect_local_uploads(&[(dir.path().join("proj"), false)], &cancel, &stopped).err(),
            Some(FAILED)
        );
        assert_eq!(
            collect_local_uploads(&[(solo.clone(), true)], &cancel, &stopped).err(),
            Some(FAILED)
        );
        // P2-1: pre-cancelled collection must abort immediately.
        let cancelled = AtomicBool::new(true);
        assert_eq!(
            collect_local_uploads(&[(dir.path().join("proj"), true)], &cancelled, &stopped).err(),
            Some(CANCELLED)
        );
        #[cfg(unix)]
        {
            assert_eq!(plan.skipped_symlinks, 1);
            assert_eq!(
                collect_local_uploads(&[(dir.path().join("top-link"), false)], &cancel, &stopped)
                    .err(),
                Some(FAILED)
            );
            // P1-1: intermediate ancestor replaced with symlink must be rejected on open.
            let outside = tempfile::tempdir().unwrap();
            let secret = outside.path().join("secret.txt");
            std::fs::write(&secret, b"top-secret").unwrap();
            let swap_root = dir.path().join("swap_root");
            std::fs::create_dir(&swap_root).unwrap();
            let canon_swap = std::fs::canonicalize(&swap_root).unwrap();
            std::os::unix::fs::symlink(outside.path(), swap_root.join("sub")).unwrap();
            assert!(
                open_upload_file_nofollow(
                    Some((&swap_root, &canon_swap)),
                    &swap_root.join("sub/secret.txt"),
                )
                .is_err()
            );
            // P1-2: local download target under symlinked subdir or dangling symlink must fail.
            let dl_root = tempfile::tempdir().unwrap();
            let dl_canon = std::fs::canonicalize(dl_root.path()).unwrap();
            std::os::unix::fs::symlink(outside.path(), dl_canon.join("escaped")).unwrap();
            assert_eq!(
                verify_local_download_target(&dl_canon, "escaped/out.txt", false).err(),
                Some(FAILED)
            );
            std::os::unix::fs::symlink(outside.path().join("missing"), dl_canon.join("dangle"))
                .unwrap();
            assert_eq!(
                verify_local_download_target(&dl_canon, "dangle", false).err(),
                Some(COLLISION)
            );
        }

        let core = crate::session::new_core(String::new());
        let id = core.state().id;
        core.link.publish(Phase::Online, String::new(), None);
        {
            let mut p = core.link.remote.panel_mut();
            p.busy = false;
            p.path = "/srv".into();
            p.revision = 5;
            p.entries = vec![
                Entry {
                    name: "proj".into(),
                    directory: true,
                    ..Default::default()
                },
                Entry {
                    name: "note.txt".into(),
                    regular: true,
                    ..Default::default()
                },
            ];
        }
        // Duplicate leaf names on upload must be rejected.
        assert!(!core.file_transfer(
            id,
            5,
            true,
            vec![
                dir.path().join("proj/a.txt").to_string_lossy().into_owned(),
                dir.path().join("a.txt").to_string_lossy().into_owned(),
            ],
            vec![false, false],
            String::new(),
        ));
        // Mismatched expected_dirs length on upload must be rejected.
        assert!(!core.file_transfer(
            id,
            5,
            true,
            vec![solo.to_string_lossy().into_owned()],
            vec![],
            String::new(),
        ));
        // Mismatched expected_dirs vs remote listing on download must be rejected.
        assert!(!core.file_transfer(
            id,
            5,
            false,
            vec!["proj".into()],
            vec![false],
            dir.path().to_string_lossy().into_owned(),
        ));
        // Downloading both a folder and a file in one batch must succeed and pin expected_dirs.
        assert!(core.file_transfer(
            id,
            5,
            false,
            vec!["proj".into(), "note.txt".into()],
            vec![],
            dir.path().to_string_lossy().into_owned(),
        ));
        let req = core.link.remote.pending.lock().unwrap().take().unwrap();
        assert!(req.op == FileOp::Download);
        assert_eq!(req.items, vec!["proj", "note.txt"]);
        assert_eq!(req.expected_dirs, vec![true, false]);
        assert_eq!(req.summary, "proj (+1)");
    }
}

#[cfg(unix)]
#[tokio::test]
#[ignore = "needs the OpenSSH sftp-server binary"]
async fn local_sftp() {
    use sha2::{Digest, Sha256};
    use std::{
        os::{fd::OwnedFd, unix::net::UnixStream},
        process::{Command, Stdio},
    };
    let home = tempfile::tempdir().unwrap();
    let source = tempfile::tempdir().unwrap();
    let output = tempfile::tempdir().unwrap();
    let (local, server) = UnixStream::pair().unwrap();
    let program = ["/usr/lib/ssh/sftp-server", "/usr/lib/openssh/sftp-server"]
        .into_iter()
        .find(|p| Path::new(p).is_file())
        .expect("OpenSSH sftp-server");
    let mut child = Command::new(program)
        .arg("-e")
        .arg("-d")
        .arg(home.path())
        .stdin(Stdio::from(OwnedFd::from(server.try_clone().unwrap())))
        .stdout(Stdio::from(OwnedFd::from(server)))
        .spawn()
        .unwrap();
    local.set_nonblocking(true).unwrap();
    let stream = tokio::net::UnixStream::from_std(local).unwrap();
    let s = Sftp::new(stream).await.unwrap();
    let r = Remote::default();
    listing(&s, &r, ".").await.unwrap();
    let path = r.panel.lock().unwrap().path.clone();
    assert_eq!(Path::new(&path), home.path().canonicalize().unwrap());
    let sub = home.path().join("한글 폴더");
    fs::create_dir(&sub).await.unwrap();
    fs::symlink(&sub, home.path().join("link")).await.unwrap();
    fs::write(sub.join("run.sh"), b"").await.unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(sub.join("run.sh"), std::fs::Permissions::from_mode(0o755))
        .await
        .unwrap();
    let go = |base: &str, name: &str| Request {
        op: FileOp::Navigate,
        path: base.into(),
        name: name.into(),
        local: PathBuf::new(),
        items: Vec::new(),
        expected_dirs: Vec::new(),
        summary: String::new(),
        mutation: None,
    };
    execute(&s, &r, go(&path, "./한글 폴더/")).await.unwrap();
    let nested = format!("{path}/한글 폴더");
    {
        let p = r.panel.lock().unwrap();
        assert_eq!(p.path, nested);
        assert!(p.entries.iter().any(|e| e.name == "run.sh" && e.executable));
    }
    let locked = sub.join("locked");
    fs::create_dir(&locked).await.unwrap();
    fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000))
        .await
        .unwrap();
    if fs::read_dir(&locked).await.is_err() {
        assert_eq!(execute(&s, &r, go(&nested, "locked")).await, Err(FAILED));
        assert_eq!(r.panel.lock().unwrap().revision, 2);
    }
    fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700))
        .await
        .unwrap();
    for invalid in ["missing", "run.sh", "../link", "../link/.."] {
        assert_eq!(execute(&s, &r, go(&nested, invalid)).await, Err(FAILED));
        let p = r.panel.lock().unwrap();
        assert_eq!(p.path, nested);
        assert_eq!(p.revision, 2);
    }
    execute(&s, &r, go(&nested, &path)).await.unwrap();
    assert_eq!(r.panel.lock().unwrap().path, path);
    for (name, bytes) in [
        ("한글 파일.bin", vec![42u8; LIST_BYTES + 135000]),
        ("empty", vec![]),
    ] {
        let file = source.path().join(name);
        fs::write(&file, &bytes).await.unwrap();
        let send = || Request {
            op: FileOp::Upload,
            path: path.clone(),
            local: PathBuf::new(),
            items: vec![file.to_string_lossy().into_owned()],
            expected_dirs: vec![false],
            summary: name.into(),
            mutation: None,
            name: name.into(),
        };
        let receive = || Request {
            op: FileOp::Download,
            path: path.clone(),
            local: output.path().into(),
            items: vec![name.into()],
            expected_dirs: vec![false],
            summary: name.into(),
            mutation: None,
            name: name.into(),
        };
        execute(&s, &r, send()).await.unwrap();
        assert!(
            r.panel
                .lock()
                .unwrap()
                .entries
                .iter()
                .any(|e| e.name == name && e.regular)
        );
        assert_eq!(execute(&s, &r, send()).await, Err(COLLISION));
        execute(&s, &r, receive()).await.unwrap();
        assert_eq!(execute(&s, &r, receive()).await, Err(COLLISION));
        let got = fs::read(output.path().join(name)).await.unwrap();
        assert_eq!(Sha256::digest(&bytes), Sha256::digest(&got));
    }
    // Multi-file + recursive folder roundtrip with nested empty folder & skipped symlink.
    let batch_dir = source.path().join("묶음 폴더");
    let batch_sub = batch_dir.join("하위");
    let batch_empty = batch_dir.join("빈 폴더");
    fs::create_dir_all(&batch_sub).await.unwrap();
    fs::create_dir_all(&batch_empty).await.unwrap();
    let f1 = batch_dir.join("one.txt");
    let f2 = batch_sub.join("two.bin");
    let extra = source.path().join("extra.txt");
    fs::write(&f1, b"alpha-1").await.unwrap();
    fs::write(&f2, b"beta-2222").await.unwrap();
    fs::write(&extra, b"gamma-3").await.unwrap();
    fs::symlink(&extra, batch_sub.join("ignored-link"))
        .await
        .unwrap();
    let send_batch = || Request {
        op: FileOp::Upload,
        path: path.clone(),
        name: "묶음 폴더".into(),
        local: PathBuf::new(),
        items: vec![
            batch_dir.to_string_lossy().into_owned(),
            extra.to_string_lossy().into_owned(),
        ],
        expected_dirs: vec![true, false],
        summary: "묶음 폴더 (+1)".into(),
        mutation: None,
    };
    let skipped = execute(&s, &r, send_batch()).await.unwrap();
    assert_eq!(skipped, 1);
    assert!(r.committing.load(Ordering::Acquire));
    r.committing.store(false, Ordering::Release);
    assert_eq!(execute(&s, &r, send_batch()).await, Err(COLLISION));
    assert!(home.path().join("묶음 폴더/하위/two.bin").is_file());
    assert!(home.path().join("묶음 폴더/빈 폴더").is_dir());
    assert!(!home.path().join("묶음 폴더/하위/ignored-link").exists());
    assert!(home.path().join("extra.txt").is_file());

    let batch_out = tempfile::tempdir().unwrap();
    let recv_batch = || Request {
        op: FileOp::Download,
        path: path.clone(),
        name: "묶음 폴더".into(),
        local: batch_out.path().into(),
        items: vec!["묶음 폴더".into(), "extra.txt".into()],
        expected_dirs: vec![true, false],
        summary: "묶음 폴더 (+1)".into(),
        mutation: None,
    };
    assert_eq!(execute(&s, &r, recv_batch()).await.unwrap(), 0);
    assert!(r.committing.load(Ordering::Acquire));
    r.committing.store(false, Ordering::Release);
    assert_eq!(execute(&s, &r, recv_batch()).await, Err(COLLISION));
    assert_eq!(
        fs::read(batch_out.path().join("묶음 폴더/one.txt"))
            .await
            .unwrap(),
        b"alpha-1"
    );
    assert_eq!(
        fs::read(batch_out.path().join("묶음 폴더/하위/two.bin"))
            .await
            .unwrap(),
        b"beta-2222"
    );
    assert!(batch_out.path().join("묶음 폴더/빈 폴더").is_dir());
    assert_eq!(
        fs::read(batch_out.path().join("extra.txt")).await.unwrap(),
        b"gamma-3"
    );

    let change = |name: &str, dest: &str, directory| Request {
        op: if dest.is_empty() {
            FileOp::Remove
        } else {
            FileOp::Rename
        },
        path: path.clone(),
        name: name.into(),
        local: PathBuf::new(),
        items: Vec::new(),
        expected_dirs: Vec::new(),
        summary: String::new(),
        mutation: Some((directory, dest.into())),
    };
    for (name, dest, dir) in [
        ("한글 파일.bin", "empty", false),
        ("empty", "../bad", false),
        ("link", "", false),
        ("한글 폴더", "", true),
        ("empty", "", true),
        ("empty", "link", false),
    ] {
        assert!(execute(&s, &r, change(name, dest, dir)).await.is_err());
    }
    assert!(sub.join("run.sh").exists());
    assert!(home.path().join("link").is_symlink());
    execute(&s, &r, change("empty", "새 이름", false))
        .await
        .unwrap();
    execute(&s, &r, change("새 이름", "", false)).await.unwrap();
    assert!(!home.path().join("새 이름").exists());
    fs::create_dir(home.path().join("blank")).await.unwrap();
    execute(&s, &r, change("blank", "renamed", true))
        .await
        .unwrap();
    execute(&s, &r, change("renamed", "", true)).await.unwrap();
    assert!(!home.path().join("renamed").exists());
    drop(s);
    let _ = child.kill();
    child.wait().unwrap();
}

#[tokio::test]
async fn audit3_o2_h1_o2_m3_o4_m2_non_utf8_disconnect_and_nofollow_upload() {
    use russh_sftp::{
        protocol::{File, Handle, Name, SftpHandle, SftpString},
        server,
    };

    // O2-M3: transport errors classify as DISCONNECTED so Refresh reconnects SFTP.
    assert_eq!(
        request_error(SftpError::IO("broken pipe".into())),
        DISCONNECTED
    );
    assert_eq!(
        request_error(SftpError::UnexpectedBehavior("closed".into())),
        DISCONNECTED
    );
    assert_eq!(request_error(SftpError::UnexpectedPacket), DISCONNECTED);
    assert_eq!(request_error(SftpError::Timeout), SLOW);

    // O4-M2: symlink local file is rejected atomically on open.
    #[cfg(unix)]
    {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real.txt");
        let link = dir.path().join("link.txt");
        std::fs::write(&real, b"hello").unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert!(open_upload_file_nofollow(None, &real).is_ok());
        assert!(open_upload_file_nofollow(None, &link).is_err());
    }

    // O2-H1: non-UTF-8 remote name does not collide with genuine U+FFFD UTF-8 name and is disabled.
    struct MixedNames(bool);
    impl server::Handler for MixedNames {
        type Error = StatusCode;
        fn unimplemented(&self) -> StatusCode {
            StatusCode::OpUnsupported
        }
        async fn realpath(
            &mut self,
            id: u32,
            _: SftpString,
        ) -> std::result::Result<Name, StatusCode> {
            Ok(Name {
                id,
                files: vec![File::dummy("/mixed")],
            })
        }
        async fn opendir(
            &mut self,
            id: u32,
            path: SftpString,
        ) -> std::result::Result<Handle, StatusCode> {
            Ok(Handle {
                id,
                handle: path.into_bytes().into(),
            })
        }
        async fn readdir(
            &mut self,
            id: u32,
            _: SftpHandle,
        ) -> std::result::Result<Name, StatusCode> {
            if self.0 {
                return Err(StatusCode::Eof);
            }
            self.0 = true;
            let mut reg_attrs = FileAttributes::default();
            reg_attrs.permissions = Some(0o100644);
            let mut valid = File::new("bad\u{FFFD}.txt", reg_attrs.clone());
            valid.longname = "valid".into();
            let mut raw = File::new(SftpString::from(b"bad\xff.txt".as_slice()), reg_attrs);
            raw.longname = "raw".into();
            Ok(Name {
                id,
                files: vec![valid, raw],
            })
        }
        async fn close(
            &mut self,
            _: u32,
            _: SftpHandle,
        ) -> std::result::Result<russh_sftp::protocol::Status, StatusCode> {
            Err(StatusCode::Ok)
        }
    }

    let (client, server) = tokio::io::duplex(32768);
    server::run(server, MixedNames(false)).await;
    let s = Sftp::new(client).await.unwrap();
    let r = Remote::default();
    listing(&s, &r, ".").await.unwrap();
    let p = r.panel.lock().unwrap();
    assert_eq!(p.entries.len(), 2);
    let valid_entry = p
        .entries
        .iter()
        .find(|e| e.name == "bad\u{FFFD}.txt")
        .unwrap();
    assert!(valid_entry.regular);
    let non_utf8_entry = p
        .entries
        .iter()
        .find(|e| e.name.ends_with("[non-UTF-8]"))
        .unwrap();
    assert!(!non_utf8_entry.regular && !non_utf8_entry.directory);
}

#[tokio::test]
async fn plan_downloads_revalidates_subdirs_and_handles_missing_attrs() {
    use russh_sftp::{
        protocol::{Attrs, File, Handle, Name, SftpHandle, SftpString},
        server,
    };

    #[derive(Clone, Copy)]
    enum Mode {
        MissingAttrs,
        UnknownForever,
        SwappedSubdirToSymlink,
    }

    struct MockSftp {
        mode: Mode,
        read_done: HashSet<String>,
    }

    impl server::Handler for MockSftp {
        type Error = StatusCode;
        fn unimplemented(&self) -> StatusCode {
            StatusCode::OpUnsupported
        }
        async fn lstat(
            &mut self,
            id: u32,
            path: SftpString,
        ) -> std::result::Result<Attrs, StatusCode> {
            let p = path.into_string().map_err(|_| StatusCode::BadMessage)?;
            let mut attrs = FileAttributes::default();
            match (self.mode, p.as_str()) {
                (_, "/root/dir") => attrs.permissions = Some(0o040755),
                (Mode::SwappedSubdirToSymlink, "/root/dir/sub") => {
                    attrs.permissions = Some(0o120777);
                }
                (_, "/root/dir/nosize.txt") => {
                    attrs.permissions = Some(0o100644);
                    attrs.size = Some(5);
                }
                (_, "/root/dir/notype.txt") => {
                    attrs.permissions = Some(0o100644);
                    attrs.size = Some(3);
                }
                (Mode::UnknownForever, "/root/dir/mystery") => {
                    attrs.permissions = None;
                    attrs.size = None;
                }
                _ => return Err(StatusCode::NoSuchFile),
            }
            Ok(Attrs { id, attrs })
        }
        async fn opendir(
            &mut self,
            id: u32,
            path: SftpString,
        ) -> std::result::Result<Handle, StatusCode> {
            Ok(Handle {
                id,
                handle: path.into_bytes().into(),
            })
        }
        async fn readdir(
            &mut self,
            id: u32,
            handle: SftpHandle,
        ) -> std::result::Result<Name, StatusCode> {
            let key = String::from_utf8_lossy(handle.as_bytes()).into_owned();
            if !self.read_done.insert(key.clone()) {
                return Err(StatusCode::Eof);
            }
            let files = match (self.mode, key.as_str()) {
                (Mode::MissingAttrs, "/root/dir") => {
                    let mut nosize = FileAttributes::default();
                    nosize.permissions = Some(0o100644);
                    nosize.size = None;
                    let notype = FileAttributes::default();
                    let mut link = FileAttributes::default();
                    link.permissions = Some(0o120777);
                    vec![
                        File::new("nosize.txt", nosize),
                        File::new("notype.txt", notype),
                        File::new("reallink", link),
                    ]
                }
                (Mode::UnknownForever, "/root/dir") => {
                    vec![File::new("mystery", FileAttributes::default())]
                }
                (Mode::SwappedSubdirToSymlink, "/root/dir") => {
                    let mut sub = FileAttributes::default();
                    sub.permissions = Some(0o040755);
                    vec![File::new("sub", sub)]
                }
                _ => Vec::new(),
            };
            Ok(Name { id, files })
        }
        async fn close(
            &mut self,
            _: u32,
            _: SftpHandle,
        ) -> std::result::Result<russh_sftp::protocol::Status, StatusCode> {
            Err(StatusCode::Ok)
        }
    }

    let make_req = |expected_dir: bool| Request {
        op: FileOp::Download,
        path: "/root".into(),
        name: "dir".into(),
        local: PathBuf::from("/tmp"),
        items: vec!["dir".into()],
        expected_dirs: vec![expected_dir],
        summary: "dir".into(),
        mutation: None,
    };

    // P2-3 + P1-3: missing type/size resolved via lstat; symlink skipped; file-vs-dir mismatch rejected.
    {
        let (client, srv) = tokio::io::duplex(32768);
        server::run(
            srv,
            MockSftp {
                mode: Mode::MissingAttrs,
                read_done: HashSet::new(),
            },
        )
        .await;
        let s = Sftp::new(client).await.unwrap();
        let r = Remote::default();
        assert_eq!(
            plan_downloads(&s, &r, &make_req(false)).await.err(),
            Some(FAILED)
        );
        let plan = plan_downloads(&s, &r, &make_req(true)).await.unwrap();
        assert_eq!(plan.skipped_symlinks, 1);
        assert_eq!(plan.total_bytes, 8);
        assert_eq!(plan.files.len(), 2);
        assert_eq!(plan.files[0].2, Some(5));
        assert_eq!(plan.files[1].2, Some(3));
    }

    // P2-3: permanently unknown file type must fail instead of silently skipping as symlink.
    {
        let (client, srv) = tokio::io::duplex(32768);
        server::run(
            srv,
            MockSftp {
                mode: Mode::UnknownForever,
                read_done: HashSet::new(),
            },
        )
        .await;
        let s = Sftp::new(client).await.unwrap();
        let r = Remote::default();
        assert_eq!(
            plan_downloads(&s, &r, &make_req(true)).await.err(),
            Some(FAILED)
        );
    }

    // P1-2: nested remote directory swapped to symlink before read_dir must fail.
    {
        let (client, srv) = tokio::io::duplex(32768);
        server::run(
            srv,
            MockSftp {
                mode: Mode::SwappedSubdirToSymlink,
                read_done: HashSet::new(),
            },
        )
        .await;
        let s = Sftp::new(client).await.unwrap();
        let r = Remote::default();
        assert_eq!(
            plan_downloads(&s, &r, &make_req(true)).await.err(),
            Some(FAILED)
        );
    }
}

#[tokio::test]
async fn partial_upload_failure_refreshes_remote_listing() {
    use russh_sftp::{
        protocol::{Attrs, File, Handle, Name, SftpHandle, SftpString, Status},
        server,
    };

    struct PartialUploadServer {
        created_dir: bool,
        listed: bool,
    }

    impl server::Handler for PartialUploadServer {
        type Error = StatusCode;
        fn unimplemented(&self) -> StatusCode {
            StatusCode::OpUnsupported
        }
        async fn lstat(&mut self, _: u32, _: SftpString) -> std::result::Result<Attrs, StatusCode> {
            Err(StatusCode::NoSuchFile)
        }
        async fn mkdir(
            &mut self,
            id: u32,
            _: SftpString,
            _: FileAttributes,
        ) -> std::result::Result<Status, StatusCode> {
            self.created_dir = true;
            Ok(Status {
                id,
                status_code: StatusCode::Ok,
                error_message: String::new(),
                language_tag: String::new(),
            })
        }
        async fn open(
            &mut self,
            _: u32,
            _: SftpString,
            _: OpenFlags,
            _: FileAttributes,
        ) -> std::result::Result<Handle, StatusCode> {
            Err(StatusCode::PermissionDenied)
        }
        async fn realpath(
            &mut self,
            id: u32,
            _: SftpString,
        ) -> std::result::Result<Name, StatusCode> {
            Ok(Name {
                id,
                files: vec![File::dummy("/srv")],
            })
        }
        async fn opendir(
            &mut self,
            id: u32,
            path: SftpString,
        ) -> std::result::Result<Handle, StatusCode> {
            self.listed = false;
            Ok(Handle {
                id,
                handle: path.into_bytes().into(),
            })
        }
        async fn readdir(
            &mut self,
            id: u32,
            _: SftpHandle,
        ) -> std::result::Result<Name, StatusCode> {
            if self.listed {
                return Err(StatusCode::Eof);
            }
            self.listed = true;
            let mut files = Vec::new();
            if self.created_dir {
                let mut attrs = FileAttributes::default();
                attrs.permissions = Some(0o040755);
                files.push(File::new("partial_dir", attrs));
            }
            Ok(Name { id, files })
        }
        async fn close(
            &mut self,
            _: u32,
            _: SftpHandle,
        ) -> std::result::Result<Status, StatusCode> {
            Err(StatusCode::Ok)
        }
    }

    let tmp = tempfile::tempdir().unwrap();
    let local_dir = tmp.path().join("partial_dir");
    std::fs::create_dir(&local_dir).unwrap();
    std::fs::write(local_dir.join("file.txt"), b"abc").unwrap();

    let (client, srv) = tokio::io::duplex(32768);
    server::run(
        srv,
        PartialUploadServer {
            created_dir: false,
            listed: false,
        },
    )
    .await;
    let s = Sftp::new(client).await.unwrap();
    let r = Remote::default();
    listing(&s, &r, "/srv").await.unwrap();
    assert!(r.panel.lock().unwrap().entries.is_empty());

    let req = Request {
        op: FileOp::Upload,
        path: "/srv".into(),
        name: "partial_dir".into(),
        local: PathBuf::new(),
        items: vec![local_dir.to_string_lossy().into_owned()],
        expected_dirs: vec![true],
        summary: "partial_dir".into(),
        mutation: None,
    };
    assert_eq!(execute(&s, &r, req).await, Err(FAILED));
    let p = r.panel.lock().unwrap();
    assert!(!p.stale);
    assert!(
        p.entries
            .iter()
            .any(|e| e.name == "partial_dir" && e.directory)
    );
}
