use crate::{
    ffi::{Phase, Profile, Token},
    session::Core,
};
use aes_gcm::{
    Aes256Gcm, KeyInit,
    aead::{Aead, Payload},
};
use argon2::{Algorithm, Argon2, Block, Params, Version};
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
};
use zeroize::{Zeroize, Zeroizing};

const FORMAT: &[u8] = b"RPV1:argon2id-v19:65536:3:4:aes256gcm\0";
const LIMIT: usize = 16 * 1024 * 1024;
pub(crate) type Key = Zeroizing<[u8; 32]>;

#[derive(Serialize, Deserialize, Clone)]
struct Account {
    id: u64,
    host: String,
    port: u16,
    fingerprint: String,
    user: String,
    password: String,
    automatic: bool,
}
impl Drop for Account {
    fn drop(&mut self) {
        self.user.zeroize();
        self.password.zeroize();
    }
}
impl Account {
    fn matches(&self, host: &str, port: u16) -> bool {
        self.host.eq_ignore_ascii_case(host) && self.port == port
    }
    fn profile(&self) -> Profile {
        Profile {
            id: self.id,
            host: self.host.clone(),
            port: self.port,
            user: self.user.clone(),
            automatic: self.automatic,
        }
    }
}
fn random<const N: usize>() -> Option<[u8; N]> {
    let mut data = [0; N];
    getrandom::fill(&mut data).ok()?;
    Some(data)
}
fn derive(password: &str, salt: &[u8; 16]) -> Option<Key> {
    let mut key = Key::default();
    let params = Params::new(65536, 3, 4, Some(32)).ok()?;
    let mut memory = Zeroizing::new(vec![Block::default(); params.block_count()]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into_with_memory(
            password.as_bytes(),
            salt,
            key.as_mut(),
            memory.as_mut_slice(),
        )
        .ok()?;
    Some(key)
}
fn exclusive(path: &Path) -> Option<Arc<File>> {
    crate::paths::ensure_directory(path.parent()?).ok()?;
    crate::paths::check_entry(path).ok()?;
    let lock = path.with_extension("lock");
    crate::paths::check_entry(&lock).ok()?;
    let file = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock)
        .ok()?;
    file.try_lock().ok()?;
    Some(Arc::new(file))
}
struct Opened {
    guard: Arc<File>,
    salt: [u8; 16],
    key: Key,
    accounts: Vec<Account>,
    output_key: Option<Arc<Key>>,
}
impl Opened {
    fn read(path: &Path, guard: Arc<File>, password: &str) -> Option<Self> {
        let mut data = Vec::new();
        File::open(path)
            .ok()?
            .take(LIMIT as u64 + 1)
            .read_to_end(&mut data)
            .ok()?;
        if data.len() > LIMIT {
            return None;
        }
        let encoded = data.strip_prefix(FORMAT)?;
        let salt = encoded.get(..16)?.try_into().ok()?;
        let nonce: [u8; 12] = encoded.get(16..28)?.try_into().ok()?;
        let key = derive(password, &salt)?;
        let cipher = Aes256Gcm::new_from_slice(key.as_ref()).ok()?;
        let plain = Zeroizing::new(
            cipher
                .decrypt(
                    &nonce.into(),
                    Payload {
                        msg: &encoded[28..],
                        aad: FORMAT,
                    },
                )
                .ok()?,
        );
        let (output_key, data) = if let Some(rest) = plain.strip_prefix(b"RPO1:") {
            let (secret, data) = rest.split_at_checked(32)?;
            (Some(Arc::new(Key::new(secret.try_into().ok()?))), data)
        } else {
            (None, plain.as_slice())
        };
        let accounts = serde_json::from_slice(data).ok()?;
        Some(Self {
            guard,
            salt,
            key,
            accounts,
            output_key,
        })
    }
    fn write(&self, path: &Path, accounts: &[Account], create: bool) -> Option<()> {
        let nonce: [u8; 12] = random()?;
        let encoded = Zeroizing::new(serde_json::to_vec(accounts).ok()?);
        let mut plain = Zeroizing::new(Vec::with_capacity(encoded.len() + 37));
        if let Some(secret) = &self.output_key {
            plain.extend_from_slice(b"RPO1:");
            plain.extend_from_slice(secret.as_slice());
        }
        plain.extend_from_slice(&encoded);
        let cipher = Aes256Gcm::new_from_slice(self.key.as_ref()).ok()?;
        let encrypted = cipher
            .encrypt(
                &nonce.into(),
                Payload {
                    msg: &plain,
                    aad: FORMAT,
                },
            )
            .ok()?;
        if FORMAT.len() + 28 + encrypted.len() > LIMIT {
            return None;
        }
        let parent = path.parent()?;
        crate::paths::ensure_directory(parent).ok()?;
        crate::paths::check_entry(path).ok()?;
        let mut tmp = tempfile::NamedTempFile::new_in(parent).ok()?;
        for bytes in [FORMAT, &self.salt, &nonce, &encrypted] {
            tmp.write_all(bytes).ok()?;
        }
        crate::storage::publish(tmp, path, create).ok()
    }
}
pub struct MasterJob {
    path: PathBuf,
    guard: Arc<File>,
    current: Zeroizing<String>,
    next: Zeroizing<String>,
    revision: u64,
    create: bool,
    opened: Option<Opened>,
}
impl MasterJob {
    pub fn derive_master(&mut self) -> bool {
        if self.current.is_empty() && self.next.is_empty() {
            return false;
        }
        let result = self.run();
        self.current.zeroize();
        self.next.zeroize();
        self.opened = result;
        self.opened.is_some()
    }
    fn run(&self) -> Option<Opened> {
        let (accounts, output_key) = if !self.current.is_empty() {
            let old = Opened::read(&self.path, self.guard.clone(), &self.current)?;
            if self.next.is_empty() {
                return Some(old);
            }
            (old.accounts, old.output_key)
        } else {
            (Vec::new(), None)
        };
        let salt = random()?;
        Some(Opened {
            guard: self.guard.clone(),
            salt,
            key: derive(&self.next, &salt)?,
            accounts,
            output_key,
        })
    }
}
struct Pending {
    token: Token,
    replaces: u64,
    account: Account,
}
pub struct Vault {
    root: PathBuf,
    path: PathBuf,
    opened: Option<Opened>,
    revision: u64,
    pending: Vec<Pending>,
}
pub fn new_vault(root: String) -> Box<Vault> {
    let root = PathBuf::from(root);
    Box::new(Vault {
        path: crate::paths::resolve_vault_path(&root),
        root,
        opened: None,
        revision: 0,
        pending: Vec::new(),
    })
}
impl Vault {
    pub fn initialized(&self) -> bool {
        !matches!(self.path.try_exists(), Ok(false))
    }
    pub fn unlocked(&self) -> bool {
        self.opened.is_some()
    }
    pub fn enable_output_key(&mut self) -> bool {
        let Some(opened) = self.opened.as_mut() else {
            return false;
        };
        if opened.output_key.is_none() {
            let Some(mut key) = random() else {
                return false;
            };
            let secret = Key::new(key);
            key.zeroize();
            opened.output_key = Some(Arc::new(secret));
            if opened.write(&self.path, &opened.accounts, false).is_none() {
                self.lock_accounts();
                return false;
            }
            self.revision += 1;
        }
        true
    }
    pub fn output_job(&self) -> Box<crate::recovery::OutputJob> {
        crate::recovery::OutputJob::new(&self.root, self.output_key())
    }
    fn output_key(&self) -> std::sync::Weak<Key> {
        self.opened
            .as_ref()
            .and_then(|v| v.output_key.as_ref())
            .map(Arc::downgrade)
            .unwrap_or_default()
    }
    pub fn lock_accounts(&mut self) {
        self.opened = None;
        self.pending.clear();
        self.revision += 1;
    }
    pub fn reset_accounts(&mut self) -> bool {
        self.lock_accounts();
        let Some(_guard) = exclusive(&self.path) else {
            return false;
        };
        let standard = crate::paths::data_dir(&self.root).join("accounts.rpv");
        if self.path == standard {
            let marker = crate::paths::vault_reset_marker(&self.root);
            let Some(parent) = marker.parent() else {
                return false;
            };
            if crate::paths::ensure_directory(parent).is_err()
                || crate::paths::check_entry(&marker).is_err()
            {
                return false;
            }
            let Ok(mut temp) = tempfile::NamedTempFile::new_in(parent) else {
                return false;
            };
            if std::io::Write::write_all(&mut temp, b"reset\n").is_err()
                || temp.as_file().sync_all().is_err()
                || crate::storage::publish(temp, &marker, false).is_err()
            {
                return false;
            }
        }
        crate::storage::remove(&self.path).is_ok()
    }
    pub fn prepare_master(
        &self,
        current: String,
        next: String,
    ) -> Result<Box<MasterJob>, &'static str> {
        let current = Zeroizing::new(current);
        let next = Zeroizing::new(next);
        let valid = match (self.initialized(), self.unlocked()) {
            (false, false) => current.is_empty() && !next.is_empty(),
            (true, false) => !current.is_empty() && next.is_empty(),
            (true, true) => !current.is_empty() && !next.is_empty(),
            (false, true) => false,
        };
        if !valid {
            return Err("Invalid vault operation");
        }
        let guard = match &self.opened {
            Some(opened) => opened.guard.clone(),
            None => exclusive(&self.path).ok_or("Cannot lock vault")?,
        };
        Ok(Box::new(MasterJob {
            path: self.path.clone(),
            guard,
            create: current.is_empty(),
            current,
            next,
            revision: self.revision,
            opened: None,
        }))
    }
    pub fn apply_master(&mut self, mut job: Box<MasterJob>) -> bool {
        if job.revision != self.revision || self.path != job.path {
            return false;
        }
        let Some(opened) = job.opened.take() else {
            return false;
        };
        let create = job.create;
        if create == self.initialized() {
            return false;
        }
        if (create || self.unlocked())
            && opened.write(&self.path, &opened.accounts, create).is_none()
        {
            self.lock_accounts();
            return false;
        }
        self.opened = Some(opened);
        self.revision += 1;
        true
    }
    pub fn profiles(&self) -> Vec<Profile> {
        self.opened
            .iter()
            .flat_map(|v| v.accounts.iter().map(Account::profile))
            .collect()
    }
    fn matching(&self, core: &Core, id: Token) -> Vec<&Account> {
        let Some((host, port, fp)) = core.verified_target(id) else {
            return Vec::new();
        };
        self.opened
            .iter()
            .flat_map(|v| v.accounts.iter())
            .filter(|a| a.matches(host, port) && a.fingerprint == fp)
            .collect()
    }
    pub fn choices(&self, core: &Core, id: Token) -> Vec<Profile> {
        self.matching(core, id)
            .into_iter()
            .map(Account::profile)
            .collect()
    }
    pub fn use_account(&self, core: &Core, id: Token, selected: u64) -> bool {
        let choices = self.matching(core, id);
        let account = if selected == 0 {
            if choices.len() != 1 || !choices[0].automatic {
                return false;
            }
            let candidate = choices[0];
            let Some(opened) = &self.opened else {
                return false;
            };
            if opened
                .accounts
                .iter()
                .any(|a| a.id != candidate.id && a.matches(&candidate.host, candidate.port))
            {
                return false;
            }
            candidate
        } else {
            let Some(a) = choices.into_iter().find(|a| a.id == selected) else {
                return false;
            };
            a
        };
        core.login(id, account.user.clone(), account.password.clone())
    }
    pub fn remember_login(
        &mut self,
        core: &Core,
        id: Token,
        user: String,
        password: String,
        automatic: bool,
    ) -> bool {
        let password = Zeroizing::new(password);
        let Some((host, port, fingerprint)) = core.verified_target(id) else {
            return false;
        };
        let Some(opened) = &self.opened else {
            return false;
        };
        if user.trim().is_empty() || password.is_empty() {
            return false;
        }
        let replaces = opened
            .accounts
            .iter()
            .find(|a| a.matches(host, port) && a.user == user)
            .map_or(0, |a| a.id);
        let Some(key) = random().map(u64::from_le_bytes) else {
            return false;
        };
        if key == 0
            || opened.accounts.iter().any(|a| a.id == key)
            || !core.login(id, user.clone(), password.to_string())
        {
            return false;
        }
        self.pending.push(Pending {
            token: id,
            replaces,
            account: Account {
                id: key,
                host: host.to_owned(),
                port,
                fingerprint,
                user,
                password: password.to_string(),
                automatic,
            },
        });
        true
    }
    pub fn cancel_remember(&mut self, id: Token) {
        self.pending.retain(|p| p.token != id);
    }
    pub fn finish_login(&mut self, core: &Core) -> bool {
        if self.pending.is_empty() {
            return true;
        }
        let state = core.state();
        if !state.reached_shell && state.phase != Phase::Closed {
            return true;
        }
        let Some(idx) = self.pending.iter().position(|p| p.token == state.id) else {
            return true;
        };
        let pending = self.pending.remove(idx);
        if !state.reached_shell {
            return true;
        }
        self.replace(pending.replaces, Some(pending.account))
    }
    pub fn edit_account(
        &mut self,
        id: u64,
        user: String,
        password: String,
        automatic: bool,
    ) -> bool {
        let password = Zeroizing::new(password);
        let Some(mut account) = self
            .opened
            .as_ref()
            .and_then(|o| o.accounts.iter().find(|a| a.id == id))
            .cloned()
        else {
            return false;
        };
        if user.trim().is_empty() || (user != account.user && password.is_empty()) {
            return false;
        }
        let Some(key) = random().map(u64::from_le_bytes) else {
            return false;
        };
        if key == 0 || key == id {
            return false;
        }
        account.id = key;
        account.user.zeroize();
        account.user = user;
        if !password.is_empty() {
            account.password.zeroize();
            account.password = password.to_string();
        }
        account.automatic = automatic;
        self.replace(id, Some(account))
    }
    pub fn delete_account(&mut self, id: u64) -> bool {
        id != 0 && self.replace(id, None)
    }
    fn replace(&mut self, id: u64, account: Option<Account>) -> bool {
        let Some(opened) = self.opened.as_mut() else {
            return false;
        };
        let mut accounts = opened.accounts.clone();
        if id != 0 {
            let Some(idx) = accounts.iter().position(|a| a.id == id) else {
                return false;
            };
            accounts.remove(idx);
        }
        if let Some(account) = account {
            if accounts.iter().any(|a| {
                a.id == account.id
                    || (a.matches(&account.host, account.port) && a.user == account.user)
            }) {
                return false;
            }
            accounts.push(account);
        }
        if opened.write(&self.path, &accounts, false).is_none() {
            self.lock_accounts();
            return false;
        }
        opened.accounts = accounts;
        self.revision += 1;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    fn master(v: &mut Vault, old: &str, next: &str) -> bool {
        let mut job = v.prepare_master(old.into(), next.into()).unwrap();
        job.derive_master() && v.apply_master(job)
    }
    fn entry() -> Account {
        Account {
            id: 1,
            host: "server.example".into(),
            port: 22,
            fingerprint: "test key".into(),
            user: "테스트계정".into(),
            password: "fake-password".into(),
            automatic: true,
        }
    }
    #[test]
    fn failed_delete_locks_vault_and_preserves_original() {
        let dir = tempfile::tempdir().unwrap();
        let mut v = new_vault(dir.path().to_string_lossy().into_owned());
        assert!(master(&mut v, "", "test phrase"));
        assert!(v.replace(0, Some(entry())));
        let original = v.path.clone();
        let bytes = fs::read(&original).unwrap();
        v.path = original.join("unwritable");
        assert!(!v.delete_account(1));
        assert!(!v.unlocked() && v.profiles().is_empty());
        assert_eq!(fs::read(&original).unwrap(), bytes);
    }

    #[test]
    fn sealed_file_unlock_change_and_reset() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_string_lossy().into_owned();
        let mut v = new_vault(root.clone());
        assert!(!v.initialized() && !v.unlocked());
        assert!(v.prepare_master(String::new(), String::new()).is_err());
        assert!(master(&mut v, "", "synthetic phrase"));
        assert!(v.replace(0, Some(entry())));
        let mut other = new_vault(root);
        assert!(
            other
                .prepare_master("synthetic phrase".into(), String::new())
                .is_err()
        );
        assert!(!other.reset_accounts());
        let ciphertext = fs::read(&v.path).unwrap();
        for value in [
            "server.example",
            "테스트계정",
            "fake-password",
            "synthetic phrase",
        ] {
            assert!(
                !ciphertext
                    .windows(value.len())
                    .any(|b| b == value.as_bytes())
            );
        }
        assert!(!v.edit_account(1, "changed".into(), "".into(), true));
        assert!(v.enable_output_key());
        let access = v.output_key();
        let saved_key = access.upgrade().unwrap().as_ref().clone();
        assert!(v.edit_account(1, "changed".into(), "fake-new".into(), false));
        assert_ne!(fs::read(&v.path).unwrap(), ciphertext);
        assert!(!master(&mut v, "wrong", "synthetic second"));
        assert!(master(&mut v, "synthetic phrase", "synthetic second"));
        v.lock_accounts();
        assert!(access.upgrade().is_none() && !v.enable_output_key());
        assert!(v.profiles().is_empty() && !v.delete_account(1));
        assert!(!master(&mut other, "synthetic phrase", ""));
        assert!(master(&mut other, "synthetic second", ""));
        assert_eq!(
            other.output_key().upgrade().unwrap().as_slice(),
            saved_key.as_slice()
        );
        let a = &other.opened.as_ref().unwrap().accounts[0];
        assert!(a.user == "changed" && a.password == "fake-new" && !a.automatic);
        assert!(other.delete_account(a.id));
        other.lock_accounts();
        let mut job = v
            .prepare_master("synthetic second".into(), "".into())
            .unwrap();
        v.lock_accounts();
        assert!(job.derive_master());
        assert!(job.opened.as_ref().unwrap().accounts.is_empty());
        assert!(!v.apply_master(job) && !v.unlocked());
        let mut corrupted = fs::read(&v.path).unwrap();
        *corrupted.last_mut().unwrap() ^= 1;
        fs::write(&v.path, &corrupted).unwrap();
        assert!(!master(&mut v, "synthetic second", ""));
        assert_eq!(fs::read(&v.path).unwrap(), corrupted);
        assert!(v.reset_accounts() && !v.initialized());
    }

    #[test]
    fn reset_does_not_reactivate_legacy_vault_file() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("userdata");
        let legacy = root.join("accounts.rpv");
        let standard = root.join("data/accounts.rpv");
        fs::create_dir_all(root.join("data")).unwrap();

        // Create legacy vault first, then create standard vault separately.
        let mut legacy_vault = Vault {
            path: legacy.clone(),
            root: root.clone(),
            opened: None,
            revision: 0,
            pending: Vec::new(),
        };
        assert!(master(&mut legacy_vault, "", "legacy-master"));
        assert!(legacy_vault.replace(0, Some(entry())));
        let legacy_bytes = fs::read(&legacy).unwrap();
        legacy_vault.lock_accounts();

        let mut std_vault = Vault {
            path: standard.clone(),
            root: root.clone(),
            opened: None,
            revision: 0,
            pending: Vec::new(),
        };
        assert!(master(&mut std_vault, "", "standard-master"));
        assert!(std_vault.replace(0, Some(entry())));
        std_vault.lock_accounts();

        let root_str = root.to_string_lossy().into_owned();
        let mut v = new_vault(root_str.clone());
        assert_eq!(v.path, standard);
        assert!(v.reset_accounts());
        assert!(!v.initialized());

        // Reopening after reset MUST stay on standard path (uninitialized) and preserve legacy file.
        let reopened = new_vault(root_str);
        assert_eq!(reopened.path, standard);
        assert!(!reopened.initialized());
        assert_eq!(fs::read(&legacy).unwrap(), legacy_bytes);
    }

    #[test]
    fn enable_output_key_bumps_revision_against_stale_master_job() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_string_lossy().into_owned();
        let mut v = new_vault(root);
        assert!(master(&mut v, "", "synthetic-pass-1"));
        let mut stale_job = v
            .prepare_master("synthetic-pass-1".into(), "synthetic-pass-2".into())
            .unwrap();
        assert!(v.enable_output_key());
        assert!(stale_job.derive_master());
        assert!(!v.apply_master(stale_job));
        assert!(v.output_key().upgrade().is_some());
    }
}
