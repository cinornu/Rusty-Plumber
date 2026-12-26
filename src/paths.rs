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

fn checked_mcp_path(path: &Path) -> io::Result<PathBuf> {
    check_syntax(path)?;
    let path = std::path::absolute(path)?;
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    check_directory(parent)?;
    check_entry(&path)?;
    Ok(path)
}

pub(crate) fn check_mcp_config_path(path: &str) -> bool {
    checked_mcp_path(Path::new(path)).is_ok()
}

pub(crate) fn write_mcp_config(path: &str, json: &str) -> io::Result<()> {
    use io::Write;
    let path = checked_mcp_path(Path::new(path))?;
    let mut temp = private_mcp_temp(path.parent().unwrap())?;
    temp.write_all(json.as_bytes())?;
    checked_mcp_path(&path)?;
    crate::storage::publish(temp, &path, false)
}

#[cfg(not(windows))]
fn private_mcp_temp(parent: &Path) -> io::Result<tempfile::NamedTempFile> {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.as_file()
        .set_permissions(fs::Permissions::from_mode(0o600))?;
    Ok(temp)
}

#[cfg(windows)]
fn private_mcp_temp(parent: &Path) -> io::Result<tempfile::NamedTempFile> {
    use std::{
        ffi::c_void,
        os::windows::{ffi::OsStrExt, io::FromRawHandle},
        ptr,
    };
    type Handle = *mut c_void;
    #[repr(C)]
    struct SecurityAttributes {
        length: u32,
        descriptor: *mut c_void,
        inherit: i32,
    }
    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn OpenProcessToken(process: Handle, access: u32, token: *mut Handle) -> i32;
        fn GetTokenInformation(
            token: Handle,
            class: u32,
            data: *mut c_void,
            size: u32,
            needed: *mut u32,
        ) -> i32;
        fn ConvertSidToStringSidW(sid: Handle, string: *mut *mut u16) -> i32;
        fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
            string: *const u16,
            revision: u32,
            descriptor: *mut Handle,
            size: *mut u32,
        ) -> i32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> Handle;
        fn LocalFree(memory: Handle) -> Handle;
        fn CreateFileW(
            name: *const u16,
            access: u32,
            share: u32,
            security: *const SecurityAttributes,
            disposition: u32,
            flags: u32,
            template: Handle,
        ) -> Handle;
    }
    use std::os::windows::io::{AsRawHandle, OwnedHandle};
    use windows_sys::Win32::{
        Foundation::{GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE},
        Storage::FileSystem::{
            CREATE_NEW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
        },
    };

    unsafe {
        let mut token = ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), 0x0008, &mut token) == 0 {
            // TOKEN_QUERY
            return Err(io::Error::last_os_error());
        }
        let token = OwnedHandle::from_raw_handle(token);
        let mut needed = 0;
        GetTokenInformation(token.as_raw_handle(), 1, ptr::null_mut(), 0, &mut needed); // TokenUser
        if needed == 0 {
            return Err(io::Error::last_os_error());
        }
        // TOKEN_USER begins with a SID pointer and requires pointer alignment.
        let mut user = vec![0usize; (needed as usize).div_ceil(size_of::<usize>())];
        if GetTokenInformation(
            token.as_raw_handle(),
            1,
            user.as_mut_ptr().cast(),
            needed,
            &mut needed,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let mut sid = ptr::null_mut();
        if ConvertSidToStringSidW(user[0] as Handle, &mut sid) == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut len = 0;
        while *sid.add(len) != 0 {
            len += 1;
        }
        let sid_text = String::from_utf16_lossy(std::slice::from_raw_parts(sid, len));
        LocalFree(sid.cast());
        let sddl: Vec<u16> = format!("D:P(A;;GA;;;{sid_text})\0")
            .encode_utf16()
            .collect();
        let mut descriptor = ptr::null_mut();
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            1,
            &mut descriptor,
            ptr::null_mut(),
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let attrs = SecurityAttributes {
            length: size_of::<SecurityAttributes>() as u32,
            descriptor,
            inherit: 0,
        };
        let result = tempfile::Builder::new().make_in(parent, |path| {
            let name: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
            let handle = CreateFileW(
                name.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                &attrs,
                CREATE_NEW,
                FILE_ATTRIBUTE_NORMAL,
                ptr::null_mut(),
            );
            if handle == INVALID_HANDLE_VALUE {
                return Err(io::Error::last_os_error());
            }
            Ok(fs::File::from_raw_handle(handle))
        });
        LocalFree(descriptor);
        result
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

    #[cfg(unix)]
    #[test]
    fn mcp_config_rejects_linked_ancestors_and_replaces_with_private_file() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("real/sub");
        fs::create_dir_all(&dir).unwrap();
        let target = dir.join("mcp.json");
        fs::write(&target, "old config").unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o644)).unwrap();
        symlink(root.path().join("real"), root.path().join("link")).unwrap();

        let alias = root.path().join("link/sub/mcp.json");
        let alias = alias.to_str().unwrap();
        assert!(!check_mcp_config_path(alias));
        assert!(write_mcp_config(alias, "must not write").is_err());
        assert_eq!(fs::read_to_string(&target).unwrap(), "old config");

        let temporary = private_mcp_temp(&dir).unwrap();
        assert_eq!(
            temporary.as_file().metadata().unwrap().permissions().mode() & 0o777,
            0o600
        );
        write_mcp_config(target.to_str().unwrap(), "new config").unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "new config");
        assert_eq!(
            fs::metadata(&target).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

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
