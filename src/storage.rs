use std::{fs, io, path::Path};
use tempfile::NamedTempFile;

#[cfg(not(windows))]
pub fn publish(temp: NamedTempFile, path: &Path, create: bool) -> io::Result<()> {
    temp.as_file().sync_all()?;
    if create {
        temp.persist_noclobber(path)?;
    } else {
        temp.persist(path)?;
    }
    sync_parent(path)
}

#[cfg(not(windows))]
pub fn remove(path: &Path) -> io::Result<()> {
    fs::remove_file(path)?;
    sync_parent(path)
}

#[cfg(not(windows))]
fn sync_parent(path: &Path) -> io::Result<()> {
    fs::File::open(path.parent().unwrap_or(Path::new(".")))?.sync_all()
}

#[cfg(windows)]
fn move_file(from: &Path, to: &Path, replace: bool) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
    };
    fn wide(path: &Path) -> io::Result<Vec<u16>> {
        let mut value: Vec<_> = path.as_os_str().encode_wide().collect();
        if value.contains(&0) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        value.push(0);
        Ok(value)
    }
    let from = wide(from)?;
    let to = wide(to)?;
    let mut flags = MOVEFILE_WRITE_THROUGH;
    if replace {
        flags |= MOVEFILE_REPLACE_EXISTING;
    }
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), flags) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(windows)]
pub fn publish(temp: NamedTempFile, path: &Path, create: bool) -> io::Result<()> {
    temp.as_file().sync_all()?;
    let (_file, source) = temp.keep()?;
    let result = move_file(&source, path, !create);
    if result.is_err() {
        let _ = fs::remove_file(source);
    }
    result
}

#[cfg(windows)]
pub fn remove(path: &Path) -> io::Result<()> {
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
    };

    let meta = fs::symlink_metadata(path)?;
    let attrs = meta.file_attributes();
    if meta.is_dir() || (attrs & FILE_ATTRIBUTE_DIRECTORY) != 0 {
        return Err(io::Error::from(io::ErrorKind::IsADirectory));
    }
    if (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    }
    let mut retired =
        NamedTempFile::new_in(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?.into_temp_path();
    move_file(path, &retired, true)?;
    // Keep the moved file if both deletion and restoration fail.
    retired.disable_cleanup(true);
    if let Err(err) = fs::remove_file(&retired) {
        let _ = move_file(&retired, path, false);
        return Err(err);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn publish_replace_and_remove() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("시험 파일");
        let write = |body: &[u8], create| {
            let mut tmp = NamedTempFile::new_in(dir.path()).unwrap();
            tmp.write_all(body).unwrap();
            publish(tmp, &path, create)
        };
        write(b"old", true).unwrap();
        assert_eq!(
            write(b"other", true).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read(&path).unwrap(), b"old");
        write(b"new", false).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"new");
        remove(&path).unwrap();
        assert_eq!(remove(&path).unwrap_err().kind(), io::ErrorKind::NotFound);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn remove_leaves_directories_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("directory");
        fs::create_dir(&path).unwrap();
        assert!(remove(&path).is_err());
        assert!(path.is_dir());
    }
}
