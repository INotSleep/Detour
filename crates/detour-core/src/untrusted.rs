//! Names and files that come from somewhere else (a server, a drive, a repository, a shared
//! folder) and become paths or reads on this computer. Every such name goes through here, so
//! that what counts as one plain name is decided in one place.

use std::io::Read;
use std::path::{Component, Path, PathBuf};

/// Names Windows opens as a device whatever folder they are in, with or without an extension
/// (`CON`, `nul.txt`, `COM1`, `LPT¹`).
pub fn windows_device(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim_end_matches(' ').to_ascii_uppercase();
    match stem.as_str() {
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" | "CLOCK$" => true,
        _ => {
            let (head, tail) = (stem.get(..3).unwrap_or_default(), stem.get(3..).unwrap_or_default());
            (head == "COM" || head == "LPT") && matches!(tail, "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")
        }
    }
}

/// Is `name` one plain file name that stays where it is put: not empty, not `.` or `..`, no
/// separator of any system (`/`, `\`), no drive or stream colon, no NUL or other control
/// characters. On Windows also not a device name, nothing Windows refuses in a name, and no
/// trailing dot or space (Windows drops them, so `a.` would be `a`).
pub fn plain_file_name(name: &str) -> bool {
    if name.is_empty() || name == "." || name == ".." || name.len() > 255 {
        return false;
    }
    if name.chars().any(|c| matches!(c, '/' | '\\' | ':') || c.is_control()) {
        return false;
    }
    if cfg!(windows) && (name.ends_with(['.', ' ']) || name.contains(['<', '>', '"', '|', '?', '*']) || windows_device(name)) {
        return false;
    }
    let mut parts = Path::new(name).components();
    matches!((parts.next(), parts.next()), (Some(Component::Normal(_)), None))
}

/// `dir` with `parts` under it, if each part is a plain file name and the result is still
/// inside `dir`.
pub fn join_inside<'a>(dir: &Path, parts: impl IntoIterator<Item = &'a str>) -> Option<PathBuf> {
    let mut out = dir.to_path_buf();
    for part in parts {
        if !plain_file_name(part) {
            return None;
        }
        out.push(part);
    }
    (out.starts_with(dir) && out != dir).then_some(out)
}

/// The longest name of a file or folder in a vault's storage.
const MAX_STORAGE_NAME: usize = 120;

/// A file or folder name in a vault's storage (a Git repository, a drive folder): what Detour
/// writes there is ASCII letters, digits, `.`, `-` and `_`. A name ending in a dot, or one
/// that is a device on Windows, can't be held as written on every member's computer, so it is
/// refused too.
pub fn storage_name(c: &str) -> bool {
    !c.is_empty()
        && c != "."
        && c != ".."
        && c.len() <= MAX_STORAGE_NAME
        && !c.ends_with('.')
        && c.chars().all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_'))
        && !windows_device(c)
}

/// A file's path in a vault's storage (`ops/<device>/00000001.json`): `/`-separated storage
/// names, at most `max_depth` of them.
pub fn storage_path(path: &str, max_depth: usize) -> bool {
    let parts: Vec<&str> = path.split('/').collect();
    parts.len() <= max_depth && parts.iter().all(|c| storage_name(c))
}

/// How a path is told apart on a file system that ignores case (Windows, macOS): two paths
/// with the same key are the same file there.
pub fn fold_key(path: &str) -> String {
    path.split('/').map(|c| c.trim_end_matches(['.', ' ']).to_lowercase()).collect::<Vec<_>>().join("/")
}

/// Reads a file that has to be a regular file of at most `max` bytes. Links, folders,
/// devices and pipes are refused without being opened.
pub fn read_regular(path: &Path, max: u64) -> std::io::Result<Vec<u8>> {
    let meta = std::fs::symlink_metadata(path)?;
    if !meta.file_type().is_file() {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "not a regular file"));
    }
    if meta.len() > max {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "file too large"));
    }
    let mut open = std::fs::OpenOptions::new();
    open.read(true);
    // Should it have been swapped for a link or a pipe since, opening it neither follows the
    // link nor waits for a writer.
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut open, libc::O_NONBLOCK | libc::O_NOFOLLOW);
    let file = open.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "not a regular file"));
    }
    let mut out = Vec::with_capacity(meta.len() as usize);
    // It could grow between the check and the read.
    file.take(max + 1).read_to_end(&mut out)?;
    if out.len() as u64 > max {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "file too large"));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_names_are_one_name() {
        for ok in ["a.txt", ".bashrc", "report (2).pdf", "имя файла", "a b"] {
            assert!(plain_file_name(ok), "{ok}");
        }
        for bad in ["", ".", "..", "a/b", "../x", "a\\b", "..\\x", "C:", "C:x", "c:\\x", "/etc", "\\\\host\\share", "a\0b", "a\nb", "a\rb", "\u{7f}", "\u{85}x", "x:stream"] {
            assert!(!plain_file_name(bad), "{bad:?}");
        }
        assert!(!plain_file_name(&"a".repeat(256)));
    }

    #[test]
    fn windows_device_names() {
        for d in ["CON", "con", "nul.txt", "COM1", "lpt9.log", "AUX ", "CONIN$", "COM¹"] {
            assert!(windows_device(d), "{d}");
        }
        for n in ["CONFIG", "COM", "COM10", "console.txt", "nully", "LPT"] {
            assert!(!windows_device(n), "{n}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn names_windows_changes_are_refused_there() {
        for bad in ["CON", "nul.txt", "a.", "a ", "...", ".. ", "a?b", "a*b", "a|b", "a<b", "a\"b"] {
            assert!(!plain_file_name(bad), "{bad:?}");
        }
    }

    #[test]
    fn joined_names_stay_inside() {
        let dir = Path::new("base");
        assert_eq!(join_inside(dir, ["a", "b.txt"]), Some(dir.join("a").join("b.txt")));
        assert_eq!(join_inside(dir, ["a", ".."]), None);
        assert_eq!(join_inside(dir, ["/etc"]), None);
        assert_eq!(join_inside(dir, ["C:\\x"]), None);
        assert_eq!(join_inside(dir, []), None);
    }

    #[test]
    fn storage_names_are_what_detour_writes() {
        assert!(storage_path("ops/0123abcd/00000001.json", 4));
        assert!(storage_path("ops/a/00000001.git-conflict-abababababab.json", 4));
        for bad in ["ops/../x", "ops/a./x", "ops/a b/x", "ops/CON/x", "ops/con.json", "a/b/c/d/e", "ops//x", "ops/a\\b", "ops/é"] {
            assert!(!storage_path(bad, 4), "{bad}");
        }
    }

    #[test]
    fn folded_paths_match_across_case_and_trailing_dots() {
        assert_eq!(fold_key("ops/DEV1/00000001.json"), fold_key("ops/dev1/00000001.json"));
        assert_eq!(fold_key("ops/dev1./x"), fold_key("ops/dev1/x"));
        assert_ne!(fold_key("ops/dev1/x"), fold_key("ops/dev2/x"));
    }

    #[test]
    fn only_regular_files_are_read() {
        let dir = std::env::temp_dir().join(format!("detour-regular-{}", crate::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("f"), b"12345").unwrap();
        assert_eq!(read_regular(&dir.join("f"), 5).unwrap(), b"12345");
        assert!(read_regular(&dir.join("f"), 4).is_err());
        assert!(read_regular(&dir, 1 << 20).is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(dir.join("f"), dir.join("l")).unwrap();
            assert!(read_regular(&dir.join("l"), 1 << 20).is_err());
        }
    }
}
