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
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{
    fs,
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    sync::{Notify, watch},
    time::timeout,
};

type Result<T> = std::result::Result<T, &'static str>;
const FAILED: &str = "File access failed. Check the path, permissions and connection.";
const COLLISION: &str = "The name is already in use or the file could not be created.";
const CANCELLED: &str = "Transfer canceled";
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
    cancel: AtomicBool,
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
            cancel: AtomicBool::new(false),
        }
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
            if !p.busy || !p.transfer {
                return false;
            }
            r.cancel.store(true, Ordering::Release);
            return true;
        }
        if p.busy || (p.path.is_empty() && op != FileOp::Refresh) {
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
        if !p.path.is_empty() {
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
async fn listing(s: &SftpSession, r: &Remote, path: &str) -> Result<()> {
    let path = s.canonicalize(path).await.map_err(|_| FAILED)?;
    if !path.starts_with('/') || !safe_path_text(&path) {
        return Err(FAILED);
    }
    let files = s.read_dir(path.as_str()).await.map_err(|_| FAILED)?;
    let mut entries = vec![];
    for item in files {
        let name = item.file_name();
        if !component(&name) {
            continue;
        }
        let kind = item.file_type();
        let attrs = item.metadata();
        entries.push(Entry {
            name,
            directory: kind.is_dir(),
            regular: kind.is_file(),
            executable: kind.is_file() && attrs.permissions.unwrap_or(0) & 0o111 != 0,
            size: attrs.len(),
        });
    }
    entries.sort_by(|a, b| {
        b.directory
            .cmp(&a.directory)
            .then_with(|| a.name.cmp(&b.name))
    });
    let mut p = r.panel.lock().unwrap();
    p.path = path;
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
        let n = src.read(&mut buf).await.map_err(|_| FAILED)?;
        if n == 0 {
            break;
        }
        if n as u64 > total - done {
            return Err("Source size changed during transfer");
        }
        dst.write_all(&buf[..n]).await.map_err(|_| FAILED)?;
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
    dst.flush().await.map_err(|_| FAILED)?;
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
    let attrs = s.symlink_metadata(remote).await.map_err(|_| FAILED)?;
    if !attrs.file_type().is_file() {
        return Err(FAILED);
    }
    let src = s.open(remote).await.map_err(|_| FAILED)?;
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
    if r.cancel.load(Ordering::Acquire) {
        return Err(CANCELLED);
    }
    tmp.persist_noclobber(dest).map_err(|_| COLLISION)?;
    Ok(())
}
async fn upload(s: &SftpSession, r: &Remote, req: &Request, target: &str) -> Result<()> {
    if !fs::symlink_metadata(&req.local)
        .await
        .map_err(|_| FAILED)?
        .is_file()
    {
        return Err(FAILED);
    }
    let file = fs::File::open(&req.local).await.map_err(|_| FAILED)?;
    let size = file.metadata().await.map_err(|_| FAILED)?.len();
    require_absent(s, target).await?;
    let tmp = child(
        &req.path,
        &format!(".rp-{:032x}.part", rand::random::<u128>()),
    );
    let mut out = s
        .open_with_flags_and_attributes(
            tmp.as_str(),
            OpenFlags::CREATE | OpenFlags::EXCLUDE | OpenFlags::WRITE,
            FileAttributes {
                permissions: Some(0o600),
                ..Default::default()
            },
        )
        .await
        .map_err(|_| FAILED)?;
    let result = async {
        copy(r, file, &mut out, size).await?;
        out.shutdown().await.map_err(|_| FAILED)?;
        if r.cancel.load(Ordering::Acquire) {
            return Err(CANCELLED);
        }
        require_absent(s, target).await?;
        s.rename(tmp.as_str(), target).await.map_err(|_| COLLISION)
    }
    .await;
    if result.is_err() {
        drop(out);
        let _ = s.remove_file(tmp).await;
    }
    result
}
async fn navigate(s: &SftpSession, r: &Remote, base: &str, input: &str) -> Result<()> {
    let mut path = if input.starts_with('/') {
        "/".to_owned()
    } else {
        base.to_owned()
    };
    for part in input.split('/') {
        match part {
            "" | "." => continue,
            ".." => {
                path.truncate(path.rfind('/').unwrap_or(0).max(1));
            }
            _ => {
                path = child(&path, part);
                let attrs = s
                    .symlink_metadata(path.as_str())
                    .await
                    .map_err(|_| FAILED)?;
                if !attrs.file_type().is_dir() {
                    return Err(FAILED);
                }
            }
        }
    }
    listing(s, r, &path).await
}
async fn require_absent(s: &SftpSession, target: &str) -> Result<()> {
    match s.symlink_metadata(target).await {
        Err(SftpError::Status(e)) if e.status_code == StatusCode::NoSuchFile => Ok(()),
        Ok(_) => Err(COLLISION),
        Err(_) => Err(FAILED),
    }
}
async fn mutate(s: &SftpSession, r: &Remote, req: &Request, target: &str) -> Result<()> {
    let (directory, new_name) = req.mutation.as_ref().ok_or(FAILED)?;
    if !component(&req.name)
        || s.canonicalize(req.path.as_str())
            .await
            .map_err(|_| FAILED)?
            != req.path
    {
        return Err(FAILED);
    }
    let kind = s
        .symlink_metadata(target)
        .await
        .map_err(|_| FAILED)?
        .file_type();
    if (*directory && !kind.is_dir()) || (!*directory && !kind.is_file()) {
        return Err(FAILED);
    }
    if req.op == FileOp::Rename {
        if !component(new_name) {
            return Err(FAILED);
        }
        let dest = child(&req.path, new_name);
        require_absent(s, &dest).await?;
        s.rename(target, dest.as_str()).await.map_err(|_| FAILED)?;
    } else if *directory {
        s.remove_dir(target)
            .await
            .map_err(|_| "Cannot delete folder. Check that it is empty and writable.")?;
    } else {
        s.remove_file(target).await.map_err(|_| FAILED)?;
    }
    if listing(s, r, &req.path).await.is_err() {
        let mut p = r.panel.lock().unwrap();
        p.entries.clear();
        p.revision += 1;
        return Err("Change applied. Refresh the folder to see it.");
    }
    Ok(())
}
async fn execute(s: &SftpSession, r: &Remote, req: Request) -> Result<()> {
    let target = child(&req.path, &req.name);
    match req.op {
        FileOp::Remove | FileOp::Rename => mutate(s, r, &req, &target).await,
        FileOp::Download => download(s, r, &target, &req.local, &req.name).await,
        FileOp::Upload => {
            upload(s, r, &req, &target).await?;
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
async fn connect(session: &Handle<Verifier>) -> Result<SftpSession> {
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
    SftpSession::new(ch.into_stream())
        .await
        .map_err(|_| "SFTP initialization failed")
}
fn finish(link: &Link, outcome: Result<()>) {
    let mut p = link.remote.panel.lock().unwrap();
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
    let s = loop {
        let opened = timeout(Duration::from_secs(12), connect(session))
            .await
            .unwrap_or(Err("SFTP connection timed out"));
        let result = match opened {
            Ok(s) => match listing(&s, r, ".").await {
                Ok(()) => break s,
                Err(_) => "Cannot list the SFTP home folder. Check the path and permissions.",
            },
            Err(reason) => reason,
        };
        finish(link, Err(result));
        r.wake.notified().await;
    };
    finish(link, Ok(()));
    loop {
        r.wake.notified().await;
        let req = r.pending.lock().unwrap().take();
        if let Some(req) = req {
            finish(link, execute(&s, r, req).await)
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
        assert!(safe_path_text("../한글 폴더/"));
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
    let s = SftpSession::new(stream).await.unwrap();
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
    for (name, bytes) in [("한글 파일.bin", vec![42u8; 135000]), ("empty", vec![])] {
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
