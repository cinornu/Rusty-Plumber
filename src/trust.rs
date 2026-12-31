use crate::ffi::{HostKey, HostKeys, Sites};
use russh::keys::ssh_key::Fingerprint;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

pub enum Decision {
    Unknown,
    Match,
    Mismatch(String),
}

#[derive(Clone, Serialize, Deserialize)]
struct Address {
    host: String,
    port: u16,
}

pub(crate) fn valid_target(host: &str, port: u16) -> bool {
    port != 0
        && !host.is_empty()
        && host.len() <= 253
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-_:".contains(&b))
}

fn small_file(path: &Path) -> io::Result<String> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() || meta.len() > 1024 {
        return Err(io::Error::other("Invalid host record"));
    }
    fs::read_to_string(path)
}

#[derive(Clone)]
pub struct Trust {
    address: Address,
    dir: PathBuf,
    path: PathBuf,
}

impl Trust {
    pub fn new(dir: PathBuf, host: &str, port: u16) -> Self {
        let host = host
            .strip_prefix('[')
            .and_then(|h| h.strip_suffix(']'))
            .unwrap_or(host);
        let normalized = host
            .parse::<std::net::IpAddr>()
            .map(|a| a.to_string())
            .unwrap_or_else(|_| host.to_ascii_lowercase());
        let mut hasher = Sha256::new();
        hasher.update(normalized.as_bytes());
        hasher.update(b":");
        hasher.update(port.to_string().as_bytes());
        let hash = format!("{:x}", hasher.finalize());
        let path = dir.join(hash);
        Self {
            dir,
            path,
            address: Address {
                host: host.to_owned(),
                port,
            },
        }
    }

    fn stored(&self) -> io::Result<Option<String>> {
        crate::paths::check_directory(&self.dir)?;
        match small_file(&self.path) {
            Ok(value) if matches!(value.parse::<Fingerprint>(), Ok(Fingerprint::Sha256(_))) => {
                Ok(Some(value))
            }
            Ok(_) => Err(io::Error::other("Invalid host fingerprint")),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }
    pub fn inspect(&self, fingerprint: &str) -> io::Result<Decision> {
        Ok(match self.stored()? {
            None => Decision::Unknown,
            Some(old) if old == fingerprint => Decision::Match,
            Some(old) => Decision::Mismatch(old),
        })
    }
    fn writer(&self) -> io::Result<fs::File> {
        crate::paths::ensure_directory(&self.dir)?;
        let lock = self.dir.join(".lock");
        crate::paths::check_entry(&lock)?;
        let file = fs::File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock)?;
        file.try_lock()?;
        Ok(file)
    }
    pub fn approve(&self, fingerprint: &str) -> io::Result<()> {
        if !matches!(
            fingerprint.parse::<Fingerprint>(),
            Ok(Fingerprint::Sha256(_))
        ) {
            return Err(io::Error::other("Invalid host fingerprint"));
        }
        let _guard = self.writer()?;
        match self.inspect(fingerprint)? {
            Decision::Match => return Ok(()),
            Decision::Mismatch(_) => return Err(io::Error::other("Host key changed")),
            Decision::Unknown => {}
        }
        let mut tmp = tempfile::NamedTempFile::new_in(&self.dir)?;
        tmp.write_all(fingerprint.as_bytes())?;
        let metadata = self.path.with_extension("json");
        let mut address = tempfile::NamedTempFile::new_in(&self.dir)?;
        serde_json::to_writer(&mut address, &self.address)?;
        crate::storage::publish(address, &metadata, false)?;
        if let Err(err) = crate::storage::publish(tmp, &self.path, true) {
            if matches!(self.stored(), Ok(None)) {
                let _ = crate::storage::remove(&metadata);
            }
            if err.kind() != io::ErrorKind::AlreadyExists
                || !matches!(self.inspect(fingerprint)?, Decision::Match)
            {
                return Err(err);
            }
        }
        Ok(())
    }
    pub fn replace(&self, expected_old: &str, fingerprint: &str) -> io::Result<()> {
        if !matches!(
            fingerprint.parse::<Fingerprint>(),
            Ok(Fingerprint::Sha256(_))
        ) {
            return Err(io::Error::other("Invalid host fingerprint"));
        }
        let _guard = self.writer()?;
        if !matches!(self.inspect(expected_old)?, Decision::Match) {
            return Err(io::Error::other("Host key changed"));
        }
        let mut tmp = tempfile::NamedTempFile::new_in(&self.dir)?;
        tmp.write_all(fingerprint.as_bytes())?;
        let metadata = self.path.with_extension("json");
        let mut address = tempfile::NamedTempFile::new_in(&self.dir)?;
        serde_json::to_writer(&mut address, &self.address)?;
        crate::storage::publish(address, &metadata, false)?;
        crate::storage::publish(tmp, &self.path, false)
    }
    fn forget(&self, expected: &str) -> io::Result<()> {
        let _guard = self.writer()?;
        if !matches!(self.inspect(expected)?, Decision::Match) {
            return Err(io::Error::other("Host key changed"));
        }
        crate::storage::remove(&self.path)?;
        match crate::storage::remove(&self.path.with_extension("json")) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }
}

pub fn host_keys(root: String, known: Sites) -> io::Result<HostKeys> {
    let dir = crate::paths::resolve_data_entry(Path::new(&root), "hosts");
    crate::paths::check_directory(&dir)?;
    let mut result = HostKeys::default();
    let files = match fs::read_dir(&dir) {
        Ok(files) => files,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(result),
        Err(e) => return Err(e),
    };
    let mut legacy = HashMap::new();
    for site in known.entries {
        if valid_target(&site.host, site.port) {
            let trust = Trust::new(dir.clone(), &site.host, site.port);
            legacy.insert(trust.path, trust.address);
        }
    }
    for file in files {
        let file = file?;
        let name = file.file_name();
        let name = name.as_encoded_bytes();
        if name.len() != 64 || !name.iter().all(u8::is_ascii_hexdigit) {
            continue;
        }
        let path = file.path();
        let address = small_file(&path.with_extension("json"))
            .ok()
            .and_then(|s| serde_json::from_str::<Address>(&s).ok())
            .filter(|a| {
                valid_target(&a.host, a.port)
                    && Trust::new(dir.clone(), &a.host, a.port).path == path
            })
            .or_else(|| legacy.remove(&path));
        let Some(address) = address else {
            result.unresolved += 1;
            continue;
        };
        let trust = Trust {
            address,
            path,
            dir: dir.clone(),
        };
        match trust.stored() {
            Ok(Some(fingerprint)) => result.entries.push(HostKey {
                host: trust.address.host,
                port: trust.address.port,
                fingerprint,
            }),
            Ok(None) => {}
            Err(_) => result.unresolved += 1,
        }
    }
    result
        .entries
        .sort_by(|a, b| (&a.host, a.port).cmp(&(&b.host, b.port)));
    Ok(result)
}

pub fn host_fingerprint(root: String, host: String, port: u16) -> io::Result<String> {
    if !valid_target(&host, port) {
        return Err(io::Error::other("Invalid destination"));
    }
    Ok(Trust::new(
        crate::paths::resolve_data_entry(Path::new(&root), "hosts"),
        &host,
        port,
    )
    .stored()?
    .unwrap_or_default())
}

pub fn forget_host_key(root: String, host: String, port: u16, expected: String) -> bool {
    valid_target(&host, port)
        && Trust::new(
            crate::paths::resolve_data_entry(Path::new(&root), "hosts"),
            &host,
            port,
        )
        .forget(&expected)
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fp(value: u8) -> String {
        Fingerprint::Sha256([value; 32]).to_string()
    }

    #[test]
    fn unknown_when_no_file() {
        let dir = tempfile::tempdir().unwrap();
        let t = Trust::new(dir.path().to_path_buf(), "example.com", 443);
        assert!(matches!(t.inspect("abc").unwrap(), Decision::Unknown));
    }

    #[test]
    fn match_after_approve() {
        let dir = tempfile::tempdir().unwrap();
        let t = Trust::new(dir.path().to_path_buf(), "example.com", 443);
        t.approve(&fp(1)).unwrap();
        assert!(matches!(t.inspect(&fp(1)).unwrap(), Decision::Match));
    }

    #[test]
    fn mismatch_on_different_key() {
        let dir = tempfile::tempdir().unwrap();
        let t = Trust::new(dir.path().to_path_buf(), "example.com", 443);
        t.approve(&fp(1)).unwrap();
        match t.inspect("wrong").unwrap() {
            Decision::Mismatch(s) => assert_eq!(s, fp(1)),
            _ => panic!("expected mismatch"),
        }
    }

    #[test]
    fn replace_updates_only_matching_old_key() {
        let dir = tempfile::tempdir().unwrap();
        let t = Trust::new(dir.path().to_path_buf(), "example.com", 443);
        t.approve(&fp(1)).unwrap();
        assert!(t.replace(&fp(9), &fp(2)).is_err());
        assert!(matches!(t.inspect(&fp(1)).unwrap(), Decision::Match));
        t.replace(&fp(1), &fp(2)).unwrap();
        assert!(matches!(t.inspect(&fp(2)).unwrap(), Decision::Match));
    }

    #[test]
    fn refuse_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        let t = Trust::new(dir.path().to_path_buf(), "example.com", 443);
        let concurrent = Trust::new(dir.path().to_path_buf(), "EXAMPLE.COM", 443);
        assert!(matches!(
            concurrent.inspect(&fp(2)).unwrap(),
            Decision::Unknown
        ));
        t.approve(&fp(2)).unwrap();
        assert!(matches!(
            concurrent.inspect(&fp(2)).unwrap(),
            Decision::Match
        ));
        concurrent.approve(&fp(2)).unwrap();
        assert!(t.approve(&fp(3)).is_err());
        assert!(matches!(t.inspect(&fp(2)).unwrap(), Decision::Match));
    }

    #[test]
    fn addresses_survive_history_removal_and_stale_deletes_fail() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_string_lossy().into_owned();
        let host = "Test.example".to_owned();
        let key = Trust::new(dir.path().join("hosts"), &host, 22);
        let second = Trust::new(dir.path().join("hosts"), &host, 2222);
        key.approve(&fp(1)).unwrap();
        second.approve(&fp(2)).unwrap();
        let data = host_keys(root.clone(), Sites::default()).unwrap();
        assert_eq!(data.entries.len(), 2);
        assert_eq!(data.entries[0].host, host);
        assert_eq!(data.entries[1].port, 2222);
        assert!(!forget_host_key(root.clone(), host.clone(), 22, fp(2)));
        assert!(forget_host_key(root.clone(), host.clone(), 22, fp(1)));
        assert!(!key.path.exists() && !key.path.with_extension("json").exists());
        assert!(matches!(second.inspect(&fp(2)).unwrap(), Decision::Match));
        assert_eq!(host_keys(root, Sites::default()).unwrap().entries.len(), 1);
    }

    #[test]
    fn failed_address_cleanup_does_not_leave_a_trusted_key() {
        let dir = tempfile::tempdir().unwrap();
        let key = Trust::new(dir.path().to_owned(), "demo.example", 22);
        key.approve(&fp(1)).unwrap();
        let metadata = key.path.with_extension("json");
        fs::remove_file(&metadata).unwrap();
        fs::create_dir(&metadata).unwrap();
        assert!(key.forget(&fp(1)).is_err());
        assert!(metadata.is_dir());
        assert!(matches!(key.inspect(&fp(1)).unwrap(), Decision::Unknown));
    }

    #[test]
    fn old_keys_use_known_targets_or_explicit_lookup() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_string_lossy().into_owned();
        let host = "legacy.example".to_owned();
        let key = Trust::new(dir.path().join("hosts"), &host, 22);
        fs::create_dir_all(&key.dir).unwrap();
        fs::write(&key.path, fp(1)).unwrap();
        let known = Sites {
            entries: vec![crate::ffi::Site {
                host: host.clone(),
                port: 22,
                ..Default::default()
            }],
            ..Default::default()
        };
        assert_eq!(
            host_keys(root.clone(), known).unwrap().entries[0].fingerprint,
            fp(1)
        );
        assert!(!key.path.with_extension("json").exists());
        fs::write(
            key.path.with_extension("json"),
            r#"{"host":"wrong.example","port":22}"#,
        )
        .unwrap();
        let list = host_keys(root.clone(), Sites::default()).unwrap();
        assert!(list.entries.is_empty() && list.unresolved == 1);
        assert_eq!(
            host_fingerprint(root.clone(), host.clone(), 22).unwrap(),
            fp(1)
        );
        assert!(host_fingerprint(root.clone(), "../bad".into(), 22).is_err());
        assert!(forget_host_key(root, host, 22, fp(1)));
    }

    #[test]
    fn port_isolation() {
        let dir = tempfile::tempdir().unwrap();
        let t1 = Trust::new(dir.path().to_path_buf(), "host", 80);
        let t2 = Trust::new(dir.path().to_path_buf(), "host", 443);
        t1.approve(&fp(4)).unwrap();
        assert!(matches!(t2.inspect(&fp(4)).unwrap(), Decision::Unknown));
    }

    #[test]
    fn ipv6_host_normalized() {
        let dir = tempfile::tempdir().unwrap();
        let t1 = Trust::new(dir.path().to_path_buf(), "::1", 443);
        let t2 = Trust::new(dir.path().to_path_buf(), "[::1]", 443);
        t1.approve(&fp(5)).unwrap();
        assert!(matches!(t2.inspect(&fp(5)).unwrap(), Decision::Match));
    }
}
