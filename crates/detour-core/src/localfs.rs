//! Files and folders on this computer that only this user may read: the data folder,
//! exported keys, recovery keys, copies of a server's files.

use std::io::Write;
use std::path::Path;

use crate::{Error, Result};

/// Creates `dir` (and what is missing above it), readable only by this user (0700 on Unix;
/// on Windows a user's own folders already are). One that is already there and belongs to
/// this user loses what group and others could do in it.
pub fn private_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
        if let Some(parent) = dir.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        match std::fs::DirBuilder::new().mode(0o700).create(dir) {
            Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(e),
            _ => {}
        }
        let meta = std::fs::symlink_metadata(dir)?;
        // SAFETY: getuid has no preconditions and cannot fail.
        let me = unsafe { libc::getuid() };
        if meta.is_dir() && meta.uid() == me && meta.permissions().mode() & 0o077 != 0 {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(meta.permissions().mode() & !0o077))?;
        }
        Ok(())
    }
    #[cfg(not(unix))]
    std::fs::create_dir_all(dir)
}

/// Creates a new folder only this user may enter; fails if something is there already.
pub fn new_private_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    return std::os::unix::fs::DirBuilderExt::mode(&mut std::fs::DirBuilder::new(), 0o700).create(dir);
    #[cfg(not(unix))]
    std::fs::create_dir(dir)
}

/// Writes a file only this user may read (0600 on Unix, an owner-only ACL on Windows). It is
/// written beside its place first and then put there, so it replaces what was there (a file
/// or a link, never what a link points to) and keeps none of its permissions.
pub fn write_private(path: &Path, contents: &[u8]) -> Result<()> {
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let tmp = path.with_file_name(format!(".{name}.{}.tmp", crate::new_id()));
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    let written = (|| -> Result<()> {
        let mut f = opts.open(&tmp)?;
        #[cfg(windows)]
        crate::keys::owner_only(&tmp)?;
        f.write_all(contents)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, path)?;
        Ok(())
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

/// Why nothing can be put in the folder `root` (a new vault's, a recording's): refused there (see `Error::CantWrite`), or something
/// else, such as a drive that isn't connected or a full disk.
pub fn cant_write(root: &Path, e: std::io::Error) -> Error {
    use std::io::ErrorKind::{NotFound, PermissionDenied};
    if !matches!(e.kind(), NotFound | PermissionDenied) || !root.ancestors().any(Path::is_dir) {
        return e.into();
    }
    let program = if cfg!(windows) { std::env::current_exe().ok().map(|p| p.display().to_string()) } else { None };
    Error::CantWrite { path: root.display().to_string(), program, message: e.to_string() }
}

/// Puts a file in place through `tmp` beside it, so a reader never sees half of it. The
/// contents are on the disk before the file takes its name: otherwise a power cut can leave
/// the name with nothing but zeros under it.
pub(crate) fn replace_file(path: &Path, tmp: &Path, contents: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    {
        let mut f = std::fs::File::create(tmp)?;
        f.write_all(contents)?;
        f.sync_all()?;
    }
    std::fs::rename(tmp, path)
}

/// Reads a JSON file that can be made again from elsewhere: a missing one is the default, and
/// so is one that can't be read as JSON, which is set aside as `<name>.broken`.
pub(crate) fn read_rebuildable<T: serde::de::DeserializeOwned + Default>(path: &Path) -> std::io::Result<T> {
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(T::default()),
        Err(e) => return Err(e),
    };
    if let Ok(v) = serde_json::from_slice(&bytes) {
        return Ok(v);
    }
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    std::fs::rename(path, path.with_file_name(format!("{name}.broken")))?;
    crate::logfile::write("warn", &format!("{name} was damaged ({} bytes): set aside and made again", bytes.len()));
    Ok(T::default())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp() -> std::path::PathBuf {
        std::env::temp_dir().join(format!("detour-localfs-{}", crate::new_id()))
    }

    #[test]
    fn a_private_file_replaces_what_was_there() {
        let dir = temp();
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("key");
        std::fs::write(&path, "old").unwrap();
        write_private(&path, b"new").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        // Nothing is left beside it.
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_link_is_replaced_not_followed() {
        let dir = temp();
        std::fs::create_dir_all(&dir).unwrap();
        let elsewhere = dir.join("elsewhere");
        std::fs::write(&elsewhere, "keep").unwrap();
        let path = dir.join("key");
        std::os::unix::fs::symlink(&elsewhere, &path).unwrap();
        write_private(&path, b"secret").unwrap();
        assert_eq!(std::fs::read_to_string(&elsewhere).unwrap(), "keep");
        assert!(!std::fs::symlink_metadata(&path).unwrap().file_type().is_symlink());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn the_data_folder_is_only_this_users() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        private_dir(&dir).unwrap();
        assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
        let inner = dir.join("a");
        private_dir(&inner).unwrap();
        assert_eq!(std::fs::metadata(&inner).unwrap().permissions().mode() & 0o777, 0o700);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
