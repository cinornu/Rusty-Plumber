use crate::{
    ffi::{Phase, Profile, Token},
    session::Core,
};
use aes_gcm::{
    Aes256Gcm, KeyInit,
    aead::{Aead, Payload},
};
use argon2::{Algorithm, Argon2, Block, Params, Version};
use ring::hkdf;
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
};
use zeroize::{Zeroize, Zeroizing};

const FORMAT_V1: &[u8] = b"RPV1:argon2id-v19:65536:3:4:aes256gcm\0";
const FORMAT_V2: &[u8] = b"RPV2:argon2id-v19:131072:3:4:hkdf-sha512:aes256gcm\0";
const FORMAT_V3: &[u8] = b"RPV3:argon2id-v19:131072:3:4:hkdf-sha512:aes256gcm\0";
const HKDF_INFO_VAULT_KEY: &[u8] = b"vault-encryption-key";
const SALT_V1_LEN: usize = 16;
const SALT_V2_LEN: usize = 32;
const NONCE_LEN: usize = 12;
const LIMIT: usize = 16 * 1024 * 1024;
pub(crate) type Key = Zeroizing<[u8; 32]>;

struct HkdfKeyLen(usize);

impl hkdf::KeyType for HkdfKeyLen {
    fn len(&self) -> usize {
        self.0
    }
}

#[derive(Serialize, Deserialize, Clone)]
struct Account {
    id: u64,
    host: String,
    port: u16,
    fingerprint: String,
    user: String,
    #[serde(default)]
    password: String,
    #[serde(default)]
    private_key: String,
    #[serde(default)]
    passphrase: String,
    automatic: bool,
}
impl Drop for Account {
    fn drop(&mut self) {
        self.user.zeroize();
        self.password.zeroize();
        self.private_key.zeroize();
        self.passphrase.zeroize();
    }
}
impl Account {
    fn matches(&self, host: &str, port: u16) -> bool {
        self.host.eq_ignore_ascii_case(host) && self.port == port
    }
    fn is_key(&self) -> bool {
        !self.private_key.is_empty()
    }
    fn profile(&self) -> Profile {
        Profile {
            id: self.id,
            host: self.host.clone(),
            port: self.port,
            user: self.user.clone(),
            automatic: self.automatic,
            is_key: self.is_key(),
        }
    }
}
fn random<const N: usize>() -> Option<[u8; N]> {
    let mut data = [0; N];
    getrandom::fill(&mut data).ok()?;
    Some(data)
}
fn derive_v1(password: &str, salt: &[u8; SALT_V1_LEN]) -> Option<Key> {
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
fn derive_v2(password: &str, salt: &[u8; SALT_V2_LEN]) -> Option<Key> {
    let mut master = Zeroizing::new([0u8; 64]);
    let params = Params::new(131072, 3, 4, Some(master.len())).ok()?;
    let mut memory = Zeroizing::new(vec![Block::default(); params.block_count()]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into_with_memory(
            password.as_bytes(),
            salt,
            master.as_mut(),
            memory.as_mut_slice(),
        )
        .ok()?;
    let prk = hkdf::Salt::new(hkdf::HKDF_SHA512, salt).extract(master.as_ref());
    let okm = prk
        .expand(&[FORMAT_V2, HKDF_INFO_VAULT_KEY], HkdfKeyLen(32))
        .ok()?;
    let mut key = Key::default();
    okm.fill(key.as_mut()).ok()?;
    Some(key)
}
fn vault_aad(format: &[u8], salt: &[u8; SALT_V2_LEN]) -> [u8; FORMAT_V2.len() + SALT_V2_LEN] {
    let mut aad = [0u8; FORMAT_V2.len() + SALT_V2_LEN];
    aad[..FORMAT_V2.len()].copy_from_slice(format);
    aad[FORMAT_V2.len()..].copy_from_slice(salt);
    aad
}
fn parse_payload(plain: &[u8]) -> Option<(Option<Arc<Key>>, Vec<Account>)> {
    let (output_key, data) = if let Some(rest) = plain.strip_prefix(b"RPO1:") {
        let (secret, data) = rest.split_at_checked(32)?;
        (Some(Arc::new(Key::new(secret.try_into().ok()?))), data)
    } else {
        (None, plain)
    };
    let accounts = serde_json::from_slice(data).ok()?;
    Some((output_key, accounts))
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
enum Loaded {
    V2(Opened),
    V1 {
        accounts: Vec<Account>,
        output_key: Option<Arc<Key>>,
    },
}
struct Opened {
    guard: Arc<File>,
    salt: [u8; SALT_V2_LEN],
    key: Key,
    accounts: Vec<Account>,
    output_key: Option<Arc<Key>>,
}
impl Opened {
    fn read(path: &Path, guard: Arc<File>, password: &str) -> Option<Loaded> {
        let mut data = Vec::new();
        File::open(path)
            .ok()?
            .take(LIMIT as u64 + 1)
            .read_to_end(&mut data)
            .ok()?;
        if data.len() > LIMIT {
            return None;
        }
        if let Some((format, encoded)) = [FORMAT_V2, FORMAT_V3]
            .into_iter()
            .find_map(|format| Some((format, data.strip_prefix(format)?)))
        {
            let salt: [u8; SALT_V2_LEN] = encoded.get(..SALT_V2_LEN)?.try_into().ok()?;
            let nonce: [u8; NONCE_LEN] = encoded
                .get(SALT_V2_LEN..SALT_V2_LEN + NONCE_LEN)?
                .try_into()
                .ok()?;
            let ciphertext = encoded.get(SALT_V2_LEN + NONCE_LEN..)?;
            let key = derive_v2(password, &salt)?;
            let cipher = Aes256Gcm::new_from_slice(key.as_ref()).ok()?;
            let aad = vault_aad(format, &salt);
            let plain = Zeroizing::new(
                cipher
                    .decrypt(
                        &nonce.into(),
                        Payload {
                            msg: ciphertext,
                            aad: &aad,
                        },
                    )
                    .ok()?,
            );
            let (output_key, accounts) = parse_payload(&plain)?;
            return Some(Loaded::V2(Self {
                guard,
                salt,
                key,
                accounts,
                output_key,
            }));
        }
        if let Some(encoded) = data.strip_prefix(FORMAT_V1) {
            let salt: [u8; SALT_V1_LEN] = encoded.get(..SALT_V1_LEN)?.try_into().ok()?;
            let nonce: [u8; NONCE_LEN] = encoded
                .get(SALT_V1_LEN..SALT_V1_LEN + NONCE_LEN)?
                .try_into()
                .ok()?;
            let ciphertext = encoded.get(SALT_V1_LEN + NONCE_LEN..)?;
            let key = derive_v1(password, &salt)?;
            let cipher = Aes256Gcm::new_from_slice(key.as_ref()).ok()?;
            let plain = Zeroizing::new(
                cipher
                    .decrypt(
                        &nonce.into(),
                        Payload {
                            msg: ciphertext,
                            aad: FORMAT_V1,
                        },
                    )
                    .ok()?,
            );
            let (output_key, accounts) = parse_payload(&plain)?;
            return Some(Loaded::V1 {
                accounts,
                output_key,
            });
        }
        None
    }
    fn write(&self, path: &Path, accounts: &[Account], create: bool) -> Option<()> {
        let nonce: [u8; NONCE_LEN] = random()?;
        let encoded = Zeroizing::new(serde_json::to_vec(accounts).ok()?);
        let mut plain = Zeroizing::new(Vec::with_capacity(encoded.len() + 37));
        if let Some(secret) = &self.output_key {
            plain.extend_from_slice(b"RPO1:");
            plain.extend_from_slice(secret.as_slice());
        }
        plain.extend_from_slice(&encoded);
        let cipher = Aes256Gcm::new_from_slice(self.key.as_ref()).ok()?;
        let format = if accounts
            .iter()
            .any(|a| a.is_key() || !a.passphrase.is_empty())
        {
            FORMAT_V3
        } else {
            FORMAT_V2
        };
        let aad = vault_aad(format, &self.salt);
        let encrypted = cipher
            .encrypt(
                &nonce.into(),
                Payload {
                    msg: &plain,
                    aad: &aad,
                },
            )
            .ok()?;
        if format.len() + SALT_V2_LEN + NONCE_LEN + encrypted.len() > LIMIT {
            return None;
        }
        let parent = path.parent()?;
        crate::paths::ensure_directory(parent).ok()?;
        crate::paths::check_entry(path).ok()?;
        let mut tmp = tempfile::NamedTempFile::new_in(parent).ok()?;
        for bytes in [format, &self.salt, &nonce, &encrypted] {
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
    migrate: bool,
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
        match result {
            Some((opened, migrate)) => {
                self.opened = Some(opened);
                self.migrate = migrate;
                true
            }
            None => {
                self.opened = None;
                self.migrate = false;
                false
            }
        }
    }
    fn run(&self) -> Option<(Opened, bool)> {
        let (accounts, output_key, phrase, migrate) = if !self.current.is_empty() {
            match Opened::read(&self.path, self.guard.clone(), &self.current)? {
                Loaded::V2(old) if self.next.is_empty() => return Some((old, false)),
                Loaded::V2(old) => (old.accounts, old.output_key, self.next.as_str(), false),
                Loaded::V1 {
                    accounts,
                    output_key,
                } => {
                    let migrate = self.next.is_empty();
                    let phrase = if migrate {
                        self.current.as_str()
                    } else {
                        self.next.as_str()
                    };
                    (accounts, output_key, phrase, migrate)
                }
            }
        } else {
            (Vec::new(), None, self.next.as_str(), false)
        };
        let salt = random()?;
        Some((
            Opened {
                guard: self.guard.clone(),
                salt,
                key: derive_v2(phrase, &salt)?,
                accounts,
                output_key,
            },
            migrate,
        ))
    }
}
struct Pending {
    token: Token,
    sequence: u64,
    replaces: u64,
    account: Account,
}
pub struct Vault {
    root: PathBuf,
    path: PathBuf,
    opened: Option<Opened>,
    revision: u64,
    pending: Vec<Pending>,
    migration_warning: bool,
}
pub fn new_vault(root: String) -> Box<Vault> {
    let root = PathBuf::from(root);
    Box::new(Vault {
        path: crate::paths::resolve_vault_path(&root),
        root,
        opened: None,
        revision: 0,
        pending: Vec::new(),
        migration_warning: false,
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
        self.migration_warning = false;
        self.revision += 1;
    }
    pub fn take_migration_warning(&mut self) -> bool {
        std::mem::take(&mut self.migration_warning)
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
            migrate: false,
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
        let mut migration_warning = false;
        if create || self.unlocked() {
            if opened.write(&self.path, &opened.accounts, create).is_none() {
                self.lock_accounts();
                return false;
            }
        } else if job.migrate && opened.write(&self.path, &opened.accounts, false).is_none() {
            migration_warning = true;
        }
        self.opened = Some(opened);
        self.migration_warning = migration_warning;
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
        let method = if account.is_key() {
            crate::session::LoginMethod::PrivateKey {
                key: Zeroizing::new(account.private_key.clone()),
                from_file: false,
                passphrase: Zeroizing::new(account.passphrase.clone()),
            }
        } else {
            crate::session::LoginMethod::Password(Zeroizing::new(account.password.clone()))
        };
        core.submit_login(id, account.user.clone(), method, Some(&account.fingerprint))
            .is_some()
    }
    pub fn remember_login(
        &mut self,
        core: &Core,
        id: Token,
        user: String,
        password: String,
        automatic: bool,
    ) -> bool {
        self.cancel_remember(id);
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
        if key == 0 || opened.accounts.iter().any(|a| a.id == key) {
            return false;
        }
        let method = crate::session::LoginMethod::Password(Zeroizing::new(password.to_string()));
        let Some(sequence) = core.submit_login(id, user.clone(), method, Some(&fingerprint)) else {
            return false;
        };
        self.pending.push(Pending {
            token: id,
            sequence,
            replaces,
            account: Account {
                id: key,
                host: host.to_owned(),
                port,
                fingerprint,
                user,
                password: password.to_string(),
                private_key: String::new(),
                passphrase: String::new(),
                automatic,
            },
        });
        true
    }
    #[allow(clippy::too_many_arguments)]
    pub fn remember_key_login(
        &mut self,
        core: &Core,
        id: Token,
        user: String,
        key: String,
        from_file: bool,
        passphrase: String,
        automatic: bool,
    ) -> bool {
        self.cancel_remember(id);
        let passphrase = Zeroizing::new(passphrase);
        let Ok(key_text) = crate::ssh::load_key_text(Zeroizing::new(key), from_file) else {
            return false;
        };
        let Some((host, port, fingerprint)) = core.verified_target(id) else {
            return false;
        };
        let Some(opened) = &self.opened else {
            return false;
        };
        if user.trim().is_empty() {
            return false;
        }
        let replaces = opened
            .accounts
            .iter()
            .find(|a| a.matches(host, port) && a.user == user)
            .map_or(0, |a| a.id);
        let Some(account_id) = random().map(u64::from_le_bytes) else {
            return false;
        };
        if account_id == 0 || opened.accounts.iter().any(|a| a.id == account_id) {
            return false;
        }
        let method = crate::session::LoginMethod::PrivateKey {
            key: Zeroizing::new(key_text.to_string()),
            from_file: false,
            passphrase: Zeroizing::new(passphrase.to_string()),
        };
        let Some(sequence) = core.submit_login(id, user.clone(), method, Some(&fingerprint)) else {
            return false;
        };
        self.pending.push(Pending {
            token: id,
            sequence,
            replaces,
            account: Account {
                id: account_id,
                host: host.to_owned(),
                port,
                fingerprint,
                user,
                password: String::new(),
                private_key: key_text.to_string(),
                passphrase: passphrase.to_string(),
                automatic,
            },
        });
        true
    }
    pub fn save_key_account(
        &mut self,
        core: &Core,
        id: Token,
        sequence: u64,
        user: String,
        key: String,
        passphrase: String,
        automatic: bool,
    ) -> bool {
        let passphrase = Zeroizing::new(passphrase);
        let Ok(key_text) = crate::ssh::load_key_text(Zeroizing::new(key), false) else {
            return false;
        };
        let Some((host, port, fingerprint)) = core.verified_online_target(id, sequence, &user)
        else {
            return false;
        };
        let Some(opened) = &self.opened else {
            return false;
        };
        if user.trim().is_empty() {
            return false;
        }
        let replaces = opened
            .accounts
            .iter()
            .find(|a| a.matches(host, port) && a.user == user)
            .map_or(0, |a| a.id);
        let Some(account_id) = random().map(u64::from_le_bytes) else {
            return false;
        };
        if account_id == 0 || opened.accounts.iter().any(|a| a.id == account_id) {
            return false;
        }
        if core
            .verified_online_target(id, sequence, &user)
            .is_none_or(|(_, _, fp)| fp != fingerprint)
        {
            return false;
        }
        self.replace(
            replaces,
            Some(Account {
                id: account_id,
                host: host.to_owned(),
                port,
                fingerprint,
                user,
                password: String::new(),
                private_key: key_text.to_string(),
                passphrase: passphrase.to_string(),
                automatic,
            }),
        )
    }
    pub fn add_password_account(
        &mut self,
        core: &Core,
        id: Token,
        user: String,
        password: String,
    ) -> u64 {
        let password = Zeroizing::new(password);
        let Some((host, port, fingerprint)) = core.verified_target(id) else {
            return 0;
        };
        let Some(opened) = &self.opened else {
            return 0;
        };
        let trimmed = user.trim();
        if trimmed.is_empty() || password.is_empty() {
            return 0;
        }
        if opened
            .accounts
            .iter()
            .any(|a| a.matches(host, port) && a.user == trimmed)
        {
            return 0;
        }
        let Some(account_id) = random().map(u64::from_le_bytes) else {
            return 0;
        };
        if account_id == 0 || opened.accounts.iter().any(|a| a.id == account_id) {
            return 0;
        }
        let account = Account {
            id: account_id,
            host: host.to_owned(),
            port,
            fingerprint,
            user: trimmed.to_owned(),
            password: password.to_string(),
            private_key: String::new(),
            passphrase: String::new(),
            automatic: false,
        };
        if self.replace(0, Some(account)) {
            account_id
        } else {
            0
        }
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
        if !core.authenticated_login(
            state.id,
            pending.sequence,
            &pending.account.user,
            &pending.account.fingerprint,
        ) {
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
        if account.is_key()
            || user.trim().is_empty()
            || (user != account.user && password.is_empty())
        {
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
    pub fn edit_key_account(
        &mut self,
        id: u64,
        user: String,
        key: String,
        passphrase: String,
        clear_passphrase: bool,
        automatic: bool,
    ) -> bool {
        let key = Zeroizing::new(key);
        let passphrase = Zeroizing::new(passphrase);
        let Some(mut account) = self
            .opened
            .as_ref()
            .and_then(|o| o.accounts.iter().find(|a| a.id == id))
            .cloned()
        else {
            return false;
        };
        if !account.is_key() || user.trim().is_empty() {
            return false;
        }
        let replacing_key = !key.trim().is_empty();
        if replacing_key && key.len() > 1024 * 1024 {
            return false;
        }
        let Some(next_id) = random().map(u64::from_le_bytes) else {
            return false;
        };
        if next_id == 0 || next_id == id {
            return false;
        }
        account.id = next_id;
        account.user.zeroize();
        account.user = user;
        if replacing_key {
            account.private_key.zeroize();
            account.private_key = key.to_string();
            account.passphrase.zeroize();
            account.passphrase = passphrase.to_string();
        } else if clear_passphrase {
            account.passphrase.zeroize();
            account.passphrase.clear();
        } else if !passphrase.is_empty() {
            account.passphrase.zeroize();
            account.passphrase = passphrase.to_string();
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
            private_key: String::new(),
            passphrase: String::new(),
            automatic: true,
        }
    }
    #[test]
    fn ssh_key_accounts_use_authenticated_rpv3_header() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("vault");
        let guard = Arc::new(File::create(temp.path().join("lock")).unwrap());
        let salt = [0x73; SALT_V2_LEN];
        let opened = Opened {
            guard: guard.clone(),
            salt,
            key: derive_v2("synthetic-master", &salt).unwrap(),
            accounts: Vec::new(),
            output_key: None,
        };
        let mut account = Account {
            id: 1,
            host: "ssh.example".into(),
            port: 22,
            fingerprint: "SHA256:test".into(),
            user: "user".into(),
            password: String::new(),
            private_key: "synthetic-key".into(),
            passphrase: "synthetic-passphrase".into(),
            automatic: false,
        };
        for passphrase_only in [false, true] {
            if passphrase_only {
                account.private_key.clear();
            }
            opened
                .write(&path, std::slice::from_ref(&account), false)
                .unwrap();
            let mut raw = fs::read(&path).unwrap();
            assert!(raw.starts_with(FORMAT_V3));
            let Some(Loaded::V2(reloaded)) = Opened::read(&path, guard.clone(), "synthetic-master")
            else {
                panic!("RPV3 did not unlock");
            };
            assert_eq!(reloaded.accounts[0].private_key, account.private_key);
            assert_eq!(reloaded.accounts[0].passphrase, account.passphrase);
            raw[..FORMAT_V2.len()].copy_from_slice(FORMAT_V2);
            fs::write(&path, &raw).unwrap();
            assert!(Opened::read(&path, guard.clone(), "synthetic-master").is_none());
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
            migration_warning: false,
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
            migration_warning: false,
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

    fn write_legacy_v1(
        path: &Path,
        password: &str,
        accounts: &[Account],
        output_key: Option<&[u8; 32]>,
    ) {
        let salt: [u8; SALT_V1_LEN] = random().unwrap();
        let nonce: [u8; NONCE_LEN] = random().unwrap();
        let key = derive_v1(password, &salt).unwrap();
        let encoded = serde_json::to_vec(accounts).unwrap();
        let mut plain = Vec::with_capacity(encoded.len() + 37);
        if let Some(secret) = output_key {
            plain.extend_from_slice(b"RPO1:");
            plain.extend_from_slice(secret);
        }
        plain.extend_from_slice(&encoded);
        let cipher = Aes256Gcm::new_from_slice(key.as_ref()).unwrap();
        let encrypted = cipher
            .encrypt(
                &nonce.into(),
                Payload {
                    msg: &plain,
                    aad: FORMAT_V1,
                },
            )
            .unwrap();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut raw = Vec::new();
        raw.extend_from_slice(FORMAT_V1);
        raw.extend_from_slice(&salt);
        raw.extend_from_slice(&nonce);
        raw.extend_from_slice(&encrypted);
        fs::write(path, raw).unwrap();
    }

    #[test]
    fn rpv2_format_binds_header_and_32byte_salt_in_aad() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_string_lossy().into_owned();
        let mut v = new_vault(root);
        assert!(master(&mut v, "", "rpv2-passphrase"));
        assert!(v.replace(0, Some(entry())));
        v.lock_accounts();

        let original = fs::read(&v.path).unwrap();
        assert!(original.starts_with(FORMAT_V2));
        assert!(original.len() > FORMAT_V2.len() + SALT_V2_LEN + NONCE_LEN + 16);

        for flip_pos in [
            0,
            FORMAT_V2.len(),
            FORMAT_V2.len() + SALT_V2_LEN - 1,
            FORMAT_V2.len() + SALT_V2_LEN,
            original.len() - 1,
        ] {
            let mut tampered = original.clone();
            tampered[flip_pos] ^= 0x01;
            fs::write(&v.path, &tampered).unwrap();
            assert!(!master(&mut v, "rpv2-passphrase", ""));
            assert_eq!(fs::read(&v.path).unwrap(), tampered);
        }

        fs::write(&v.path, &original).unwrap();
        assert!(master(&mut v, "rpv2-passphrase", ""));
        assert_eq!(fs::read(&v.path).unwrap(), original);
    }

    #[test]
    fn legacy_rpv1_migrates_losslessly_to_rpv2_and_preserves_output_key() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_string_lossy().into_owned();
        let mut v = new_vault(root);
        let saved_output_key = [0x42u8; 32];
        write_legacy_v1(&v.path, "legacy-pass", &[entry()], Some(&saved_output_key));
        let legacy_bytes = fs::read(&v.path).unwrap();
        assert!(legacy_bytes.starts_with(FORMAT_V1));

        assert!(!master(&mut v, "wrong-pass", ""));
        assert_eq!(fs::read(&v.path).unwrap(), legacy_bytes);

        assert!(master(&mut v, "legacy-pass", ""));
        assert!(v.unlocked());
        let migrated_bytes = fs::read(&v.path).unwrap();
        assert!(migrated_bytes.starts_with(FORMAT_V2));
        assert_ne!(migrated_bytes, legacy_bytes);
        assert_eq!(
            v.output_key().upgrade().unwrap().as_slice(),
            &saved_output_key
        );
        let account = &v.opened.as_ref().unwrap().accounts[0];
        assert_eq!(account.host, "server.example");
        assert_eq!(account.user, "테스트계정");
        assert_eq!(account.password, "fake-password");
        assert!(account.automatic);

        v.lock_accounts();
        assert!(master(&mut v, "legacy-pass", ""));
        assert_eq!(fs::read(&v.path).unwrap(), migrated_bytes);
        assert_eq!(
            v.output_key().upgrade().unwrap().as_slice(),
            &saved_output_key
        );
        assert_eq!(v.profiles().len(), 1);
    }

    #[test]
    fn legacy_rpv1_without_output_key_migrates_to_rpv2() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_string_lossy().into_owned();
        let mut v = new_vault(root);
        write_legacy_v1(&v.path, "legacy-no-out", &[entry()], None);
        assert!(fs::read(&v.path).unwrap().starts_with(FORMAT_V1));

        assert!(master(&mut v, "legacy-no-out", ""));
        assert!(fs::read(&v.path).unwrap().starts_with(FORMAT_V2));
        assert!(!v.take_migration_warning());
        assert!(v.output_key().upgrade().is_none());
        assert_eq!(v.profiles().len(), 1);
    }

    #[test]
    fn legacy_rpv1_migration_write_failure_unlocks_and_sets_warning() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_string_lossy().into_owned();
        let mut v = new_vault(root);
        let original_path = v.path.clone();
        let saved_output_key = [0x24u8; 32];
        write_legacy_v1(&v.path, "legacy-ro", &[entry()], Some(&saved_output_key));
        let legacy_bytes = fs::read(&original_path).unwrap();

        let mut job = v.prepare_master("legacy-ro".into(), String::new()).unwrap();
        assert!(job.derive_master());
        let unwritable = dir.path().join("unwritable_dir");
        fs::create_dir(&unwritable).unwrap();
        v.path = unwritable.clone();
        job.path = unwritable;
        assert!(v.apply_master(job));
        assert!(v.unlocked());
        assert!(v.take_migration_warning());
        assert!(!v.take_migration_warning());
        assert_eq!(
            v.output_key().upgrade().unwrap().as_slice(),
            &saved_output_key
        );
        assert_eq!(v.profiles().len(), 1);
        assert_eq!(fs::read(&original_path).unwrap(), legacy_bytes);
    }

    #[test]
    fn ssh_key_account_encrypted_in_rpv2_and_editable() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_string_lossy().into_owned();
        let mut v = new_vault(root.clone());
        assert!(master(&mut v, "", "synthetic-master"));
        let key_entry = Account {
            id: 42,
            host: "keyhost.example".into(),
            port: 2222,
            fingerprint: "SHA256:testfp".into(),
            user: "keyuser".into(),
            password: String::new(),
            private_key: "-----BEGIN OPENSSH PRIVATE KEY-----\nSYNTHETICKEYBODY\n-----END OPENSSH PRIVATE KEY-----".into(),
            passphrase: "synthetic-passphrase".into(),
            automatic: true,
        };
        assert!(v.replace(0, Some(entry())));
        assert!(v.replace(0, Some(key_entry)));

        let profiles = v.profiles();
        assert_eq!(profiles.len(), 2);
        assert!(!profiles[0].is_key);
        assert!(profiles[1].is_key);
        assert_eq!(profiles[1].user, "keyuser");

        // Ensure neither key body nor passphrase appears in plaintext on disk.
        let ciphertext = fs::read(&v.path).unwrap();
        for secret in ["SYNTHETICKEYBODY", "synthetic-passphrase", "keyuser"] {
            assert!(
                !ciphertext
                    .windows(secret.len())
                    .any(|b| b == secret.as_bytes())
            );
        }

        // Password edit rejects SSH key account; key edit rejects password account.
        assert!(!v.edit_account(42, "keyuser".into(), "pw".into(), false));
        assert!(!v.edit_key_account(1, "테스트계정".into(), "k".into(), "".into(), false, false));

        // Update username + keep key + clear passphrase.
        assert!(v.edit_key_account(
            42,
            "renamed".into(),
            String::new(),
            String::new(),
            true,
            false
        ));
        let edited = v
            .opened
            .as_ref()
            .unwrap()
            .accounts
            .iter()
            .find(|a| a.is_key())
            .unwrap();
        assert_eq!(edited.user, "renamed");
        assert!(edited.private_key.contains("SYNTHETICKEYBODY"));
        assert!(edited.passphrase.is_empty());
        assert!(!edited.automatic);

        // Replace key + set new passphrase.
        let edited_id = edited.id;
        assert!(v.edit_key_account(
            edited_id,
            "renamed".into(),
            "NEW-SYNTHETIC-KEY".into(),
            "new-pass".into(),
            false,
            true,
        ));
        v.lock_accounts();

        let mut other = new_vault(root);
        assert!(master(&mut other, "synthetic-master", ""));
        let reloaded = other
            .opened
            .as_ref()
            .unwrap()
            .accounts
            .iter()
            .find(|a| a.is_key())
            .unwrap();
        assert_eq!(reloaded.private_key, "NEW-SYNTHETIC-KEY");
        assert_eq!(reloaded.passphrase, "new-pass");
        assert!(reloaded.automatic);
    }

    #[test]
    fn legacy_json_payload_without_key_fields_parses_cleanly() {
        let legacy = br#"[{"id":7,"host":"old.example","port":22,"fingerprint":"fp","user":"u","password":"p","automatic":false}]"#;
        let (out, accounts) = parse_payload(legacy).unwrap();
        assert!(out.is_none());
        assert_eq!(accounts.len(), 1);
        assert!(!accounts[0].is_key());
        assert_eq!(accounts[0].password, "p");
        assert!(accounts[0].private_key.is_empty());
        assert!(accounts[0].passphrase.is_empty());
    }
}
