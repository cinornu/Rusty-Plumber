use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Tab {
    host: String,
    port: u16,
    color: String,
    phase: u8,
    group: i32,
    order: i32,
    vertical: bool,
    weight: i32,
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
    fn targets(&self) -> HashMap<(&str, u16), usize> {
        let mut result = HashMap::new();
        for t in self.windows.iter().flat_map(|w| &w.tabs) {
            *result.entry((t.host.as_str(), t.port)).or_default() += 1;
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
    tmp.persist(dir.join(name))?;
    Ok(())
}

pub fn open_recovery(root: String) -> io::Result<Box<Recovery>> {
    let dir = Path::new(&root).join("data/recovery");
    fs::create_dir_all(&dir)?;
    let guard = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join(".lock"))?;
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
        Ok(saved)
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
}
