use crate::{
    ffi::Token,
    session::{Core, Link},
    terminal::RECOVERY_BYTES,
    vault::Key,
};
use aes_gcm::{
    Aes256Gcm, KeyInit,
    aead::{Aead, Payload},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Weak},
    time::{SystemTime, UNIX_EPOCH},
};
use zeroize::{Zeroize, Zeroizing};

fn default_true() -> bool {
    true
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Tab {
    host: String,
    port: u16,
    #[serde(default = "default_true")]
    sftp_enabled: bool,
    color: String,
    phase: u8,
    group: i32,
    order: i32,
    vertical: bool,
    weight: i32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    output: String,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Window {
    rect: [i32; 4],
    maximized: bool,
    floating: bool,
    origin: i32,
    active: i32,
    book: u8,
    outer: [i32; 2],
    left: [i32; 2],
    tabs: Vec<Tab>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    seq: u64,
    saved: i64,
    clean: bool,
    windows: Vec<Window>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileData {
    schema: u32,
    snapshot: Snapshot,
    sha256: String,
}
pub struct Recovery {
    _guard: File,
    dir: PathBuf,
    last: Option<FileData>,
    fallback: bool,
    damaged: bool,
    revisions: HashMap<String, (Token, u64)>,
}

fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

impl Snapshot {
    fn digest(&self) -> io::Result<String> {
        let size = |v: i32| (0..=1_000_000).contains(&v);
        if self.windows.len() > 64 || self.windows.iter().map(|w| w.tabs.len()).sum::<usize>() > 512
        {
            return Err(invalid());
        }
        let mut ids = HashSet::new();
        for w in &self.windows {
            let n = w.tabs.len() as i32;
            if !(0..n.max(1)).contains(&w.active)
                || w.book > 1
                || w.floating && n != 1
                || !(-1..self.windows.len() as i32).contains(&w.origin)
                || !w.rect.iter().all(|v| v.unsigned_abs() <= 1_000_000)
                || w.rect[2] <= 0
                || w.rect[3] <= 0
                || !w.outer.into_iter().chain(w.left).all(size)
            {
                return Err(invalid());
            }
            for t in &w.tabs {
                if !crate::trust::valid_target(&t.host, t.port)
                    || !t.output.is_empty() && (!valid_id(&t.output) || !ids.insert(&t.output))
                    || t.phase > 5
                    || !(-1..n).contains(&t.group)
                    || !(-1..n).contains(&t.order)
                    || !size(t.weight)
                    || !(t.color.is_empty()
                        || t.color.len() == 7
                            && t.color.starts_with('#')
                            && t.color[1..].bytes().all(|b| b.is_ascii_hexdigit()))
                {
                    return Err(invalid());
                }
            }
        }
        Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(self)?)))
    }
    fn targets(&self) -> HashMap<(&str, u16, &str), usize> {
        let mut result = HashMap::new();
        for t in self.windows.iter().flat_map(|w| &w.tabs) {
            *result
                .entry((t.host.as_str(), t.port, t.output.as_str()))
                .or_default() += 1;
        }
        result
    }
}
fn read(path: &Path) -> io::Result<Option<FileData>> {
    let meta = match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        other => other?,
    };
    if !meta.is_file() || meta.len() > 1024 * 1024 {
        return Err(io::ErrorKind::Unsupported.into());
    }
    let json: serde_json::Value =
        serde_json::from_slice(&fs::read(path)?).map_err(|_| invalid())?;
    if json.get("schema").is_some_and(|v| v != 1) {
        return Err(io::ErrorKind::Unsupported.into());
    }
    let data: FileData = serde_json::from_value(json).map_err(|_| invalid())?;
    if data.snapshot.digest()? != data.sha256 {
        return Err(invalid());
    }
    Ok(Some(data))
}

fn write(dir: &Path, name: &str, data: &FileData) -> io::Result<()> {
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(&serde_json::to_vec(data)?)?;
    tmp.as_file().sync_all()?;
    if read(tmp.path())?.is_none_or(|v| v.sha256 != data.sha256) {
        return Err(invalid());
    }
    crate::storage::publish(tmp, &dir.join(name), false)
}

pub fn open_recovery(root: String) -> io::Result<Box<Recovery>> {
    let dir = crate::paths::recovery_dir(Path::new(&root));
    crate::paths::ensure_directory(&dir)?;
    let lock = dir.join(".lock");
    crate::paths::check_entry(&lock)?;
    let guard = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock)?;
    guard.try_lock()?;
    let mut damaged = false;
    let mut load = |name: &str| match read(&dir.join(name)) {
        Err(e) if e.kind() == io::ErrorKind::InvalidData => {
            damaged = true;
            Ok(None)
        }
        other => other,
    };
    let current = load("current.json")?;
    let previous = load("previous.json")?;
    let fallback = current.is_none() && previous.is_some();
    Ok(Box::new(Recovery {
        _guard: guard,
        dir,
        last: current.or(previous),
        fallback,
        damaged,
        revisions: HashMap::new(),
    }))
}
impl Recovery {
    pub fn read_workspace(&self) -> io::Result<String> {
        match &self.last {
            Some(v) => Ok(
                serde_json::json!({"fallback":self.fallback, "snapshot":v.snapshot}).to_string(),
            ),
            None if self.damaged => Err(invalid()),
            None => Ok(String::new()),
        }
    }
    pub fn clear_workspace(&mut self) -> io::Result<()> {
        for name in ["previous.json", "current.json"] {
            match fs::remove_file(self.dir.join(name)) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        }
        self.last = None;
        self.damaged = false;
        self.fallback = false;
        self.clear_outputs()?;
        Ok(())
    }
    pub fn save_workspace(&mut self, data: String, clean: bool) -> io::Result<i64> {
        if self.last.is_none() && self.damaged {
            return Err(invalid());
        }
        let saved = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_secs() as i64;
        let seq = self
            .last
            .as_ref()
            .map_or(0, |v| v.snapshot.seq)
            .checked_add(1)
            .ok_or_else(invalid)?;
        let snapshot = Snapshot {
            seq,
            saved,
            clean,
            windows: serde_json::from_str(&data)?,
        };
        let next = FileData {
            schema: 1,
            sha256: snapshot.digest()?,
            snapshot,
        };
        if let Some(old) = &self.last {
            let remaining = next.snapshot.targets();
            let removed = old
                .snapshot
                .targets()
                .iter()
                .any(|(key, n)| remaining.get(key).unwrap_or(&0) < n);
            write(
                &self.dir,
                "previous.json",
                if removed { &next } else { old },
            )?;
        }
        write(&self.dir, "current.json", &next)?;
        self.last = Some(next);
        self.fallback = false;
        self.damaged = false;
        let keep: HashSet<String> = self
            .last
            .as_ref()
            .unwrap()
            .snapshot
            .windows
            .iter()
            .flat_map(|w| &w.tabs)
            .map(|t| t.output.clone())
            .filter(|id| !id.is_empty())
            .collect();
        let keep_refs: HashSet<&str> = keep.iter().map(String::as_str).collect();
        self.prune_outputs(&keep_refs)?;
        Ok(saved)
    }
}

fn valid_id(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn binding(id: &str, host: &str, port: u16) -> io::Result<Vec<u8>> {
    if !valid_id(id) || !crate::trust::valid_target(host, port) {
        return Err(invalid());
    }
    Ok(serde_json::to_vec(&(
        "RustyPlumber/output/1",
        id,
        host,
        port,
    ))?)
}

pub struct OutputJob {
    dir: PathBuf,
    key: Weak<Key>,
    sources: HashMap<String, (Token, Arc<Link>, String, u16)>,
}
impl OutputJob {
    pub(crate) fn new(root: &Path, key: Weak<Key>) -> Box<Self> {
        Box::new(Self {
            dir: crate::paths::recovery_dir(root),
            key,
            sources: HashMap::new(),
        })
    }
    pub fn collect_output(&mut self, id: String, core: &Core) {
        let state = core.state();
        if let Some((host, port)) = core.endpoint()
            && state.reached_shell
            && valid_id(&id)
        {
            self.sources
                .insert(id, (state.id, core.link.clone(), host.clone(), *port));
        }
    }
    fn cipher(&self) -> io::Result<Aes256Gcm> {
        let key = self.key.upgrade().ok_or(io::ErrorKind::PermissionDenied)?;
        Aes256Gcm::new_from_slice(key.as_slice()).map_err(|_| invalid())
    }
    pub fn read_output(&self, id: String, host: String, port: u16) -> io::Result<String> {
        let aad = binding(&id, &host, port)?;
        let cipher = self.cipher()?;
        let path = self.dir.join(format!("{id}.rpo"));
        let meta = match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(String::new()),
            other => other?,
        };
        if !meta.is_file() {
            return Err(invalid());
        }
        let mut data = Vec::new();
        File::open(path)?
            .take((RECOVERY_BYTES + 29) as u64)
            .read_to_end(&mut data)?;
        if !(28..=RECOVERY_BYTES + 28).contains(&data.len()) {
            return Err(invalid());
        }
        let nonce: [u8; 12] = data[..12].try_into().unwrap();
        let mut plain = cipher
            .decrypt(
                &nonce.into(),
                Payload {
                    msg: &data[12..],
                    aad: &aad,
                },
            )
            .map_err(|_| invalid())?;
        if self.key.strong_count() == 0 {
            plain.zeroize();
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        String::from_utf8(plain).map_err(|e| {
            let mut bytes = e.into_bytes();
            bytes.zeroize();
            invalid()
        })
    }
}

impl Recovery {
    fn prune_outputs(&mut self, keep: &HashSet<&str>) -> io::Result<()> {
        self.revisions.retain(|id, _| keep.contains(id.as_str()));
        for entry in fs::read_dir(&self.dir)? {
            let entry = entry?;
            let name = entry.file_name();
            if let Some(id) = name.to_str().and_then(|s| s.strip_suffix(".rpo"))
                && valid_id(id)
                && !keep.contains(id)
            {
                crate::storage::remove(&entry.path())?;
            }
        }
        Ok(())
    }
    pub fn clear_outputs(&mut self) -> io::Result<()> {
        self.prune_outputs(&HashSet::new())
    }
    pub fn save_outputs(&mut self, job: Box<OutputJob>) -> io::Result<()> {
        if self.dir != job.dir {
            return Err(invalid());
        }
        let Some(data) = &self.last else {
            return Err(invalid());
        };
        let mut result = Ok(());
        for tab in data.snapshot.windows.iter().flat_map(|w| &w.tabs) {
            let id = &tab.output;
            let Some((token, link, host, port)) = job.sources.get(id) else {
                continue;
            };
            if host != &tab.host || *port != tab.port {
                return Err(invalid());
            }
            let (revision, text) = {
                let screen = link.screen.lock().unwrap();
                let revision = (*token, screen.received());
                if revision.1 == 0 || self.revisions.get(id) == Some(&revision) {
                    continue;
                }
                (revision, Zeroizing::new(screen.recent_output()))
            };
            let save = || -> io::Result<()> {
                let aad = binding(id, host, *port)?;
                let mut nonce = [0u8; 12];
                getrandom::fill(&mut nonce).map_err(|_| invalid())?;
                let encrypted = job
                    .cipher()?
                    .encrypt(
                        &nonce.into(),
                        Payload {
                            msg: text.as_bytes(),
                            aad: &aad,
                        },
                    )
                    .map_err(|_| invalid())?;
                let mut tmp = tempfile::NamedTempFile::new_in(&self.dir)?;
                tmp.write_all(&nonce)?;
                tmp.write_all(&encrypted)?;
                if job.key.strong_count() == 0 {
                    return Err(io::ErrorKind::PermissionDenied.into());
                }
                crate::storage::publish(tmp, &self.dir.join(format!("{id}.rpo")), false)
            };
            match save() {
                Ok(()) => {
                    self.revisions.insert(id.clone(), revision);
                }
                Err(err) => {
                    result = Err(err);
                }
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn layout(host: &str) -> String {
        serde_json::json!([{"rect":[0,0,900,600],"maximized":false,"floating":false,"origin":-1,
            "active":0,"book":0,"outer":[300,600],"left":[200,400],
            "tabs":[{"host":host,"port":22,"color":"","phase":4,"group":-1,"order":-1,"vertical":false,"weight":0}]}]).to_string()
    }
    #[test]
    fn workspace_sftp_defaults_enabled_and_roundtrips_disabled() {
        let legacy = layout("ssh.example");
        let mut data: serde_json::Value = serde_json::from_str(&legacy).unwrap();
        let tab = &mut data[0]["tabs"][0];
        assert!(
            serde_json::from_value::<Tab>(tab.clone())
                .unwrap()
                .sftp_enabled
        );
        tab["sftp_enabled"] = false.into();
        let decoded: Tab = serde_json::from_value(tab.clone()).unwrap();
        assert_eq!(
            serde_json::to_value(decoded).unwrap()["sftp_enabled"],
            false
        );
    }
    #[test]
    fn encrypted_output_is_bound_to_one_tab_and_unlock() {
        use crate::{ffi::Phase, session::new_core, vault::new_vault};
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_string_lossy().into_owned();
        let mut vault = new_vault(root.clone());
        let mut init = vault
            .prepare_master(String::new(), "test phrase".into())
            .unwrap();
        assert!(init.derive_master() && vault.apply_master(init) && vault.enable_output_key());
        let mut store = open_recovery(root.clone()).unwrap();
        let id = "a".repeat(32);
        let other = "b".repeat(32);
        let host = "demo.example";
        let mut data: serde_json::Value = serde_json::from_str(&layout(host)).unwrap();
        let tabs = data[0]["tabs"].as_array_mut().unwrap();
        tabs[0]["output"] = "../bad".into();
        assert!(store.save_workspace(data.to_string(), false).is_err());
        data[0]["tabs"][0]["output"] = id.clone().into();
        let mut extra = data[0]["tabs"][0].clone();
        data[0]["tabs"].as_array_mut().unwrap().push(extra.clone());
        assert!(store.save_workspace(data.to_string(), false).is_err());
        extra["output"] = other.clone().into();
        data[0]["tabs"][1] = extra;
        store.save_workspace(data.to_string(), false).unwrap();
        let make = |msg: &str| {
            let mut c = new_core(root.clone());
            assert!(c.restore_tab(host.into(), 22));
            let mut idle = new_core(root.clone());
            std::mem::swap(&mut c.link, &mut idle.link);
            assert!(c.link.publish(Phase::Online, String::new(), None));
            c.link.feed(msg.as_bytes());
            c
        };
        let first = make("private 한글");
        let second = make("second");
        let take = || {
            let mut job = vault.output_job();
            job.collect_output(id.clone(), &first);
            job.collect_output(other.clone(), &second);
            job
        };
        store.save_outputs(take()).unwrap();
        let path = store.dir.join(format!("{id}.rpo"));
        let duplicate = store.dir.join(format!("{other}.rpo"));
        let bytes = fs::read(&path).unwrap();
        assert!(!bytes.windows(7).any(|v| v == b"private"));
        assert!(!store.read_workspace().unwrap().contains("private"));
        store.save_outputs(take()).unwrap();
        assert_eq!(bytes, fs::read(&path).unwrap());
        let read = vault.output_job();
        assert_eq!(
            read.read_output(id.clone(), host.into(), 22).unwrap(),
            "private 한글\n"
        );
        assert!(read.read_output(id.clone(), host.into(), 2222).is_err());
        fs::write(&duplicate, &bytes).unwrap();
        assert!(read.read_output(other.clone(), host.into(), 22).is_err());
        first.link.feed(b"late");
        let late = take();
        vault.lock_accounts();
        assert!(store.save_outputs(late).is_err());
        assert_eq!(bytes, fs::read(&path).unwrap());
        assert_eq!(
            read.read_output(id.clone(), host.into(), 22)
                .unwrap_err()
                .kind(),
            io::ErrorKind::PermissionDenied
        );
        data[0]["tabs"].as_array_mut().unwrap().pop();
        store.save_workspace(data.to_string(), true).unwrap();
        assert!(path.is_file() && !duplicate.exists());
        drop(store);
        let mut store = open_recovery(root).unwrap();
        let mut unlock = vault
            .prepare_master("test phrase".into(), String::new())
            .unwrap();
        assert!(unlock.derive_master() && vault.apply_master(unlock));
        assert_eq!(
            read.read_output(id.clone(), host.into(), 22)
                .unwrap_err()
                .kind(),
            io::ErrorKind::PermissionDenied
        );
        let reader = vault.output_job();
        assert_eq!(
            reader.read_output(id.clone(), host.into(), 22).unwrap(),
            "private 한글\n"
        );
        fs::write(&path, &bytes[..bytes.len() - 1]).unwrap();
        assert!(reader.read_output(id, host.into(), 22).is_err());
        store.clear_workspace().unwrap();
        assert!(!path.exists());
    }
    #[test]
    fn snapshots_check_integrity_and_never_revive_removed_targets() {
        let dir = tempfile::tempdir().unwrap();
        let open = || open_recovery(dir.path().to_string_lossy().into_owned());
        let mut store = open().unwrap();
        assert!(open().is_err());
        assert!(store.read_workspace().unwrap().is_empty());
        let data = layout("demo.example");
        assert!(store.save_workspace(layout("invalid host"), false).is_err());
        assert!(
            store
                .save_workspace(data.replace("\"color\"", "\"secret\":1,\"color\""), false)
                .is_err()
        );
        store.save_workspace(data.clone(), false).unwrap();
        store.save_workspace(data, true).unwrap();
        let path = store.dir.join("current.json");
        let previous = store.dir.join("previous.json");
        drop(store);
        let store = open().unwrap();
        assert!(store.last.as_ref().unwrap().snapshot.clean);
        drop(store);
        let corrupted = fs::read_to_string(&path)
            .unwrap()
            .replace("demo.example", "other.example");
        fs::write(&path, corrupted).unwrap();
        let mut store = open().unwrap();
        assert!(store.fallback && !store.last.as_ref().unwrap().snapshot.clean);
        store.save_workspace(layout("next.example"), false).unwrap();
        assert!(
            !fs::read_to_string(&previous)
                .unwrap()
                .contains("demo.example")
        );
        store.clear_workspace().unwrap();
        assert!(!path.exists() && !previous.exists());
        drop(store);
        fs::write(&path, r#"{"schema":2}"#).unwrap();
        assert!(open().is_err());
        assert_eq!(fs::read_to_string(path).unwrap(), r#"{"schema":2}"#);
    }

    #[test]
    fn memory_cache_tracks_disk_when_output_cleanup_fails() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_string_lossy().into_owned();
        let mut store = open_recovery(root).unwrap();
        let id = "a".repeat(32);
        let mut data: serde_json::Value = serde_json::from_str(&layout("first.example")).unwrap();
        data[0]["tabs"][0]["output"] = id.clone().into();
        store.save_workspace(data.to_string(), false).unwrap();
        // Replace the output path with a non-empty directory so prune_outputs fails after current.json is written.
        let blocker = store.dir.join(format!("{id}.rpo"));
        fs::create_dir(&blocker).unwrap();
        fs::write(blocker.join("keep"), b"x").unwrap();

        assert!(
            store
                .save_workspace(layout("second.example"), true)
                .is_err()
        );
        let cached = store.read_workspace().unwrap();
        assert!(cached.contains("second.example"));
        assert!(cached.contains("\"clean\":true"));

        assert!(store.clear_workspace().is_err());
        assert!(store.read_workspace().unwrap().is_empty());
        assert!(!store.dir.join("current.json").exists());
        assert!(!store.dir.join("previous.json").exists());
    }
}
