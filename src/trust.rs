use sha2::{Digest, Sha256};
use std::fs;
use std::io::{self, Write};
use std::path::PathBuf;

pub enum Decision {
    Unknown,
    Match,
    Mismatch(String),
}

pub struct Trust {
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
        Self { dir, path }
    }

    pub fn inspect(&self, fingerprint: &str) -> io::Result<Decision> {
        match fs::read_to_string(&self.path) {
            Ok(stored) => {
                if stored == fingerprint {
                    Ok(Decision::Match)
                } else {
                    Ok(Decision::Mismatch(stored))
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Decision::Unknown),
            Err(e) => Err(e),
        }
    }

    pub fn approve(&self, fingerprint: &str) -> io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        let mut tmp = tempfile::NamedTempFile::new_in(&self.dir)?;
        tmp.write_all(fingerprint.as_bytes())?;
        tmp.as_file().sync_all()?;
        match tmp.persist_noclobber(&self.path) {
            Ok(_) => Ok(()),
            Err(err)
                if err.error.kind() == io::ErrorKind::AlreadyExists
                    && matches!(self.inspect(fingerprint)?, Decision::Match) =>
            {
                Ok(())
            }
            Err(err) => Err(err.error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        t.approve("abc123").unwrap();
        assert!(matches!(t.inspect("abc123").unwrap(), Decision::Match));
    }

    #[test]
    fn mismatch_on_different_key() {
        let dir = tempfile::tempdir().unwrap();
        let t = Trust::new(dir.path().to_path_buf(), "example.com", 443);
        t.approve("abc123").unwrap();
        match t.inspect("wrong").unwrap() {
            Decision::Mismatch(s) => assert_eq!(s, "abc123"),
            _ => panic!("expected mismatch"),
        }
    }

    #[test]
    fn refuse_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        let t = Trust::new(dir.path().to_path_buf(), "example.com", 443);
        let concurrent = Trust::new(dir.path().to_path_buf(), "EXAMPLE.COM", 443);
        assert!(matches!(
            concurrent.inspect("first").unwrap(),
            Decision::Unknown
        ));
        t.approve("first").unwrap();
        assert!(matches!(
            concurrent.inspect("first").unwrap(),
            Decision::Match
        ));
        concurrent.approve("first").unwrap();
        assert!(t.approve("second").is_err());
        assert!(matches!(t.inspect("first").unwrap(), Decision::Match));
    }

    #[test]
    fn port_isolation() {
        let dir = tempfile::tempdir().unwrap();
        let t1 = Trust::new(dir.path().to_path_buf(), "host", 80);
        let t2 = Trust::new(dir.path().to_path_buf(), "host", 443);
        t1.approve("key80").unwrap();
        assert!(matches!(t2.inspect("key80").unwrap(), Decision::Unknown));
    }

    #[test]
    fn ipv6_host_normalized() {
        let dir = tempfile::tempdir().unwrap();
        let t1 = Trust::new(dir.path().to_path_buf(), "::1", 443);
        let t2 = Trust::new(dir.path().to_path_buf(), "[::1]", 443);
        t1.approve("key").unwrap();
        assert!(matches!(t2.inspect("key").unwrap(), Decision::Match));
    }
}
