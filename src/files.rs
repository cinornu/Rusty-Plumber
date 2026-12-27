use crate::{
    ffi::{self, Entry, FileOp, Panel, Phase, Token},
    session::{Core, Link},
    ssh::Verifier,
};
use russh::{ChannelMsg, client::Handle};
use russh_sftp::{
    client::{SftpSession, error::Error as SftpError},
    protocol::{FileAttributes, OpenFlags, StatusCode},
};
use std::{
    path::{Path, PathBuf},
    pin::Pin,
    sync::{
        Arc, Mutex,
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
        let client = SftpSession::new(tokio::io::join(input, writer))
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
    mutation: Option<(bool, String)>,
}
pub struct Remote {
    pub selected: watch::Sender<bool>,
    pub system: Mutex<ffi::SystemInfo>,
    panel: Mutex<Panel>,
    pending: Mutex<Option<Request>>,
    wake: Notify,
    stop: Notify,
    stopped: AtomicBool,
    cancel: AtomicBool,
    committing: AtomicBool,
}
impl Default for Remote {
    fn default() -> Self {
        Self {
            selected: watch::channel(false).0,
            system: Default::default(),
            panel: Mutex::new(Panel {
                busy: true,
                message: "Loading home folder".into(),
                ..Default::default()
            }),
            pending: Default::default(),
            wake: Notify::new(),
            stop: Notify::new(),
            stopped: AtomicBool::new(false),
            cancel: AtomicBool::new(false),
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
impl Core {
    pub fn panel(&self, revision: u64) -> Panel {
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
        let state = self.state();
        if state.id != id || state.phase != Phase::Online {
            return false;
        }
        let r = &self.link.remote;
        let mut p = r.panel.lock().unwrap();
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
        let transfer = matches!(op, FileOp::Download | FileOp::Upload);
        if transfer && (!local.is_absolute() || !portable(&name)) {
            return false;
        }
        if op == FileOp::Upload && local.file_name().and_then(|n| n.to_str()) != Some(name.as_str())
        {
            return false;
        }
        if matches!(op, FileOp::Download | FileOp::Enter)
            && (!component(&name)
                || !p.entries.iter().any(|e| {
                    e.name == name
                        && if op == FileOp::Download {
                            e.regular
                        } else {
                            e.directory
                        }
                }))
        {
            return false;
        }
        p.busy = true;
        p.transfer = transfer;
        p.complete = false;
        p.done = 0;
        p.total = 0;
        p.filename = if transfer {
            name.clone()
        } else {
            String::new()
        };
        p.message = match op {
            FileOp::Upload => "Uploading".into(),
            FileOp::Download => "Downloading".into(),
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
                mutation,
            });
        }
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
    let mut p = r.panel.lock().unwrap();
    p.path = path;
    p.stale = false;
    p.revision += 1;
    p.entries = entries;
    Ok(())
}
async fn copy(
    r: &Remote,
    mut src: impl AsyncRead + Unpin,
    mut dst: impl AsyncWrite + Unpin,
    total: u64,
) -> Result<()> {
    let mut buf = vec![0; 32768];
    let mut done = 0;
    {
        let mut panel = r.panel.lock().unwrap();
        panel.done = 0;
        panel.total = total;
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
        if n as u64 > total - done {
            return Err("Source size changed during transfer");
        }
        progress(dst.write_all(&buf[..n])).await?;
        done += n as u64;
        if done == total || last.elapsed() >= Duration::from_millis(80) {
            r.panel.lock().unwrap().done = done;
            ffi::wake();
            last = Instant::now();
        }
    }
    if done != total {
        return Err("Source size changed during transfer");
    }
    progress(dst.flush()).await?;
    if r.cancel.load(Ordering::Acquire) {
        return Err(CANCELLED);
    }
    Ok(())
}
async fn download(
    s: &SftpSession,
    r: &Remote,
    remote: &str,
    folder: &Path,
    name: &str,
) -> Result<()> {
    let attrs = request(s.symlink_metadata(remote)).await?;
    if !attrs.file_type().is_file() {
        return Err(FAILED);
    }
    let src = request(s.open(remote)).await?;
    let dir = fs::canonicalize(folder).await.map_err(|_| FAILED)?;
    let dest = dir.join(name);
    if fs::try_exists(&dest).await.map_err(|_| FAILED)? {
        return Err(COLLISION);
    }
    let (file, tmp) = tempfile::NamedTempFile::new_in(dir)
        .map_err(|_| FAILED)?
        .into_parts();
    let mut output = fs::File::from_std(file);
    copy(r, src, &mut output, attrs.size.ok_or(FAILED)?).await?;
    output.sync_all().await.map_err(|_| FAILED)?;
    drop(output);
    {
        let _guard = r.panel.lock().unwrap();
        if r.cancel.load(Ordering::Acquire) {
            return Err(CANCELLED);
        }
        r.committing.store(true, Ordering::Release);
    }
    tmp.persist_noclobber(dest).map_err(|_| COLLISION)?;
    Ok(())
}
fn open_upload_file_nofollow(path: &Path) -> std::io::Result<(std::fs::File, u64)> {
    crate::paths::check_entry(path)?;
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
    Ok((file, meta.len()))
}

async fn upload(s: &SftpSession, r: &Remote, req: &Request, target: &str) -> Result<()> {
    let local = req.local.clone();
    let (std_file, size) = tokio::task::spawn_blocking(move || open_upload_file_nofollow(&local))
        .await
        .map_err(|_| FAILED)?
        .map_err(|_| FAILED)?;
    let file = fs::File::from_std(std_file);
    require_absent(s, target).await?;
    let tmp = child(
        &req.path,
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
            copy(r, file, &mut out, size).await?;
            progress(out.shutdown()).await?;
            {
                let _guard = r.panel.lock().unwrap();
                if r.cancel.load(Ordering::Acquire) || r.is_stopped() {
                    return Err(CANCELLED);
                }
                r.committing.store(true, Ordering::Release);
            }
            require_absent(s, target).await?;
            request(s.rename(tmp.as_str(), target))
                .await
                .map_err(|e| if e == SLOW { SLOW } else { COLLISION })
        } => res,
    };
    if result.is_err() {
        drop(out);
        let _ = timeout(Duration::from_secs(2), s.remove_file(tmp)).await;
    }
    result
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
        let mut p = r.panel.lock().unwrap();
        p.entries.clear();
        p.revision += 1;
        return Err("Change applied. Refresh the folder to see it.");
    }
    Ok(())
}
async fn execute(s: &Sftp, r: &Remote, req: Request) -> Result<()> {
    let target = child(&req.path, &req.name);
    match req.op {
        FileOp::Remove | FileOp::Rename => timeout(LIST_TIME, mutate(s, r, &req, &target))
            .await
            .unwrap_or(Err(SLOW)),
        FileOp::Download => download(&s.client, r, &target, &req.local, &req.name).await,
        FileOp::Upload => {
            upload(&s.client, r, &req, &target).await?;
            listing(s, r, &req.path)
                .await
                .map_err(|_| "Upload complete · Could not refresh folder")
        }
        FileOp::Enter | FileOp::Navigate => navigate(s, r, &req.path, &req.name).await,
        FileOp::Home => listing(s, r, ".").await,
        FileOp::Parent => listing(s, r, &child(&req.path, "..")).await,
        FileOp::Refresh => listing(s, r, &req.path).await,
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
fn finish(link: &Link, outcome: Result<()>) {
    let mut p = link.remote.panel.lock().unwrap();
    link.remote.committing.store(false, Ordering::Release);
    p.busy = false;
    p.complete = outcome.is_ok() && p.transfer;
    p.message = match outcome {
        Err(reason) => reason.into(),
        Ok(()) if p.transfer => "Complete".into(),
        Ok(()) => String::new(),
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
                None => listing(s, r, ".").await.map_err(|reason| match reason {
                    FAILED => "Cannot list the SFTP home folder. Check the path and permissions.",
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
            let mut panel = r.panel.lock().unwrap();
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
            let mut p = core.link.remote.panel.lock().unwrap();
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
        *core.link.remote.panel.lock().unwrap() = Panel {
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
    fn transfer_pins_path_and_attempt() {
        let core = crate::session::new_core(String::new());
        let dir = tempfile::tempdir().unwrap();
        let id = core.state().id;
        let remote = &core.link.remote;
        core.link.publish(Phase::Online, String::new(), None);
        *remote.panel.lock().unwrap() = Panel {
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
        *r.panel.lock().unwrap() = Panel {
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
        let data = vec![1u8; 70000];
        let mut out = vec![];
        copy(&r, &data[..], &mut out, 70000).await.unwrap();
        assert_eq!(out, data);
        assert_eq!(r.panel.lock().unwrap().done, 70000);
        r.cancel.store(true, Ordering::Relaxed);
        assert_eq!(copy(&r, &data[..], &mut out, 70000).await, Err(CANCELLED));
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
            local: file.clone(),
            mutation: None,
            name: name.into(),
        };
        let receive = || Request {
            op: FileOp::Download,
            path: path.clone(),
            local: output.path().into(),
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
    let change = |name: &str, dest: &str, directory| Request {
        op: if dest.is_empty() {
            FileOp::Remove
        } else {
            FileOp::Rename
        },
        path: path.clone(),
        name: name.into(),
        local: PathBuf::new(),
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
        assert!(open_upload_file_nofollow(&real).is_ok());
        assert!(open_upload_file_nofollow(&link).is_err());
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
