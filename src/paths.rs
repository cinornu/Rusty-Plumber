use std::{
    env, fs, io,
    path::{Component, Path, PathBuf},
};

pub(crate) fn resolve_portable_root() -> io::Result<PathBuf> {
    let base = match env::var_os("RP_PORTABLE_ROOT").filter(|value| !value.is_empty()) {
        Some(value) => PathBuf::from(value),
        None => env::current_exe()?
            .parent()
            .ok_or_else(|| io::Error::other("Executable path has no parent directory"))?
            .to_path_buf(),
    };
    Ok(base.join("userdata"))
}

pub(crate) fn default_portable_root() -> PathBuf {
    let selected = resolve_portable_root().unwrap_or_default();
    // Keep a rejected selection intact for the fallible startup check.
    normalize_root(&selected).unwrap_or(selected)
}

fn check_syntax(path: &Path) -> io::Result<()> {
    if path.as_os_str().as_encoded_bytes().contains(&0)
        || path.components().any(|c| c == Component::ParentDir)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Portable paths cannot contain NUL or parent traversal",
        ));
    }
    Ok(())
}

pub(crate) fn normalize_root(root: &Path) -> io::Result<PathBuf> {
    if root.as_os_str().is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Empty portable root",
        ));
    }
    check_syntax(root)?;
    let root: PathBuf = std::path::absolute(root)?.components().collect();
    check_directory(&root)?;
    Ok(root)
}

fn reject_link(meta: &fs::Metadata) -> io::Result<()> {
    #[cfg(windows)]
    use std::os::windows::fs::MetadataExt;
    let linked = meta.file_type().is_symlink();
    #[cfg(windows)]
    let linked = linked || meta.file_attributes() & 0x400 != 0; // FILE_ATTRIBUTE_REPARSE_POINT
    if linked {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Symbolic link or reparse point in portable path",
        ));
    }
    Ok(())
}

pub(crate) fn check_directory(dir: &Path) -> io::Result<()> {
    check_syntax(dir)?;
    let mut current = PathBuf::new();
    for component in std::path::absolute(dir)?.components() {
        current.push(component.as_os_str());
        if !matches!(component, Component::Normal(_)) {
            continue;
        }
        match fs::symlink_metadata(&current) {
            Ok(meta) => {
                reject_link(&meta)?;
                if !meta.is_dir() {
                    return Err(io::ErrorKind::NotADirectory.into());
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

pub(crate) fn ensure_directory(dir: &Path) -> io::Result<()> {
    check_directory(dir)?;
    fs::create_dir_all(dir)?;
    check_directory(dir)
}

pub(crate) fn check_entry(path: &Path) -> io::Result<()> {
    check_syntax(path)?;
    match fs::symlink_metadata(path) {
        Ok(meta) => reject_link(&meta),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

pub(crate) fn data_dir(root: &Path) -> PathBuf {
    root.join("data")
}
pub(crate) fn logs_dir(root: &Path) -> PathBuf {
    root.join("logs")
}
pub(crate) fn settings_write_path(root: &Path) -> PathBuf {
    root.join("settings.toml")
}

fn prefer_existing(standard: PathBuf, legacy: PathBuf) -> PathBuf {
    // An inaccessible path or broken link must not silently reactivate legacy data.
    if check_directory(standard.parent().unwrap()).is_err() {
        return standard;
    }
    match fs::symlink_metadata(&standard) {
        Err(e)
            if e.kind() == io::ErrorKind::NotFound
                && !matches!(fs::symlink_metadata(&legacy), Err(e) if e.kind() == io::ErrorKind::NotFound) =>
        {
            legacy
        }
        Ok(meta)
            if meta.is_dir()
                && reject_link(&meta).is_ok()
                && fs::read_dir(&standard).is_ok_and(|mut entries| entries.next().is_none())
                && fs::symlink_metadata(&legacy)
                    .is_ok_and(|meta| meta.is_dir() && reject_link(&meta).is_ok())
                && fs::read_dir(&legacy)
                    .is_ok_and(|mut entries| matches!(entries.next(), Some(Ok(_)))) =>
        {
            legacy
        }
        _ => standard,
    }
}

pub(crate) fn settings_read_path(root: &Path) -> PathBuf {
    settings_write_path(root)
}
pub(crate) fn resolve_data_entry(root: &Path, name: &str) -> PathBuf {
    prefer_existing(data_dir(root).join(name), root.join(name))
}
pub(crate) fn vault_reset_marker(root: &Path) -> PathBuf {
    data_dir(root).join(".accounts-reset")
}
pub(crate) fn resolve_vault_path(root: &Path) -> PathBuf {
    let standard = data_dir(root).join("accounts.rpv");
    let marker = vault_reset_marker(root);
    if !matches!(fs::symlink_metadata(&marker), Err(e) if e.kind() == io::ErrorKind::NotFound) {
        return standard;
    }
    prefer_existing(standard, root.join("accounts.rpv"))
}
pub(crate) fn recovery_dir(root: &Path) -> PathBuf {
    data_dir(root).join("recovery")
}
#[cfg(unix)]
pub(crate) fn ai_socket_dir(root: &Path) -> PathBuf {
    data_dir(root).join("ai")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn userdata_layout_separates_settings_data_and_logs() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("userdata");
        assert_eq!(settings_write_path(&root), root.join("settings.toml"));
        assert_eq!(settings_read_path(&root), root.join("settings.toml"));
        assert_eq!(
            resolve_data_entry(&root, "sessions.sqlite3"),
            root.join("data/sessions.sqlite3")
        );
        assert_eq!(
            resolve_data_entry(&root, "accounts.rpv"),
            root.join("data/accounts.rpv")
        );
        assert_eq!(resolve_data_entry(&root, "hosts"), root.join("data/hosts"));
        assert_eq!(recovery_dir(&root), root.join("data/recovery"));
        assert_eq!(logs_dir(&root), root.join("logs"));
        #[cfg(unix)]
        assert_eq!(ai_socket_dir(&root), root.join("data/ai"));
        assert!(default_portable_root().ends_with("userdata"));
    }

    #[test]
    fn legacy_flat_data_entries_remain_readable_until_data_copy_exists() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("accounts.rpv"), b"legacy").unwrap();
        assert_eq!(
            resolve_data_entry(root, "accounts.rpv"),
            root.join("accounts.rpv")
        );
        fs::create_dir_all(data_dir(root)).unwrap();
        fs::write(data_dir(root).join("accounts.rpv"), b"new").unwrap();
        assert_eq!(
            resolve_data_entry(root, "accounts.rpv"),
            root.join("data/accounts.rpv")
        );
    }

    #[test]
    fn empty_standard_hosts_does_not_hide_legacy_records() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let legacy = root.join("hosts");
        let standard = root.join("data/hosts");
        fs::create_dir(&legacy).unwrap();
        fs::create_dir_all(&standard).unwrap();
        assert_eq!(resolve_data_entry(root, "hosts"), standard);
        fs::write(legacy.join("record"), b"legacy").unwrap();
        assert_eq!(resolve_data_entry(root, "hosts"), legacy);
        fs::write(standard.join("record"), b"new").unwrap();
        assert_eq!(resolve_data_entry(root, "hosts"), standard);
    }

    #[cfg(unix)]
    #[test]
    fn linked_standard_hosts_does_not_reactivate_legacy_records() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let legacy = root.join("hosts");
        let standard = root.join("data/hosts");
        let empty = root.join("empty");
        fs::create_dir(&legacy).unwrap();
        fs::write(legacy.join("record"), b"legacy").unwrap();
        fs::create_dir(&empty).unwrap();
        fs::create_dir(data_dir(root)).unwrap();
        symlink(&empty, &standard).unwrap();
        assert_eq!(resolve_data_entry(root, "hosts"), standard);
    }

    #[test]
    fn vault_output_job_uses_userdata_recovery_not_nested_data_dir() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("userdata");
        let root_str = root.to_string_lossy().into_owned();
        let mut vault = crate::vault::new_vault(root_str.clone());
        let mut job = vault
            .prepare_master(String::new(), "portable-test-passphrase-123".into())
            .unwrap();
        assert!(job.derive_master() && vault.apply_master(job));
        assert!(vault.enable_output_key());
        assert!(root.join("data/accounts.rpv").exists());

        let mut rec = crate::recovery::open_recovery(root_str).unwrap();
        rec.save_workspace("[]".into(), true).unwrap();
        let out_job = vault.output_job();
        assert!(rec.save_outputs(out_job).is_ok());
        assert!(root.join("data/recovery").exists());
        assert!(!root.join("data/data/recovery").exists());
    }

    #[test]
    fn traversal_and_symlink_roots_are_rejected() {
        assert!(normalize_root(Path::new("../escape")).is_err());
        assert!(normalize_root(Path::new("")).is_err());
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let dir = tempfile::tempdir().unwrap();
            let real = dir.path().join("real");
            fs::create_dir_all(&real).unwrap();
            let link = dir.path().join("link");
            symlink(&real, &link).unwrap();
            assert!(normalize_root(&link).is_err());
            assert!(ensure_directory(&link.join("userdata")).is_err());
        }
    }

    #[cfg(unix)]
    #[test]
    fn readonly_portable_root_fails_without_falling_back() {
        use std::os::unix::fs::PermissionsExt;
        // Skip only if running as root where chmod 0555 does not block writes.
        if fs::metadata("/").is_ok() && env::var("USER").as_deref() == Ok("root") {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let locked = dir.path().join("readonly_app");
        fs::create_dir_all(&locked).unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();

        let userdata = locked.join("userdata");
        let ud_str = userdata.to_string_lossy().into_owned();
        let defaults = crate::settings::load_settings(ud_str.clone()).unwrap();
        let write_err = crate::settings::store_settings(ud_str.clone(), defaults);
        let rec_err = crate::recovery::open_recovery(ud_str.clone());
        let book = crate::book::open_book(ud_str);
        let wait_for_book = |previous| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
            loop {
                let sites = book.sites(previous);
                if sites.version > previous || std::time::Instant::now() >= deadline {
                    break sites;
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        };
        let opened = wait_for_book(0);
        let queued = book.change(
            crate::ffi::BookOp::Visit,
            "test.invalid".into(),
            22,
            String::new(),
        );
        let saved = wait_for_book(opened.version);
        drop(book);

        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(write_err.is_err());
        assert!(rec_err.is_err());
        assert!(opened.version > 0 && opened.failed);
        assert!(queued && saved.version > opened.version && saved.failed);
        assert!(saved.entries.is_empty());
        assert!(!userdata.exists());
    }
}
