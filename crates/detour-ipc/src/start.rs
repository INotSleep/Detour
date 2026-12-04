//! Reaching the core: connect to the one that runs, or start it first.

use std::ffi::OsString;
use std::io;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use crate::{Client, socket_name};

/// Starts a program on its own: no console window, not stopped by Ctrl+C in the
/// terminal that started it, outliving its starter.
pub fn start_process(program: &Path, args: &[OsString]) -> io::Result<()> {
    start_process_with(program, args, &[])
}

/// `start_process` with environment variables of its own.
pub fn start_process_with(program: &Path, args: &[OsString], envs: &[(&str, &std::ffi::OsStr)]) -> io::Result<()> {
    let mut cmd = Command::new(program);
    cmd.args(args).envs(envs.iter().copied()).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    cmd.spawn().map(|_| ())
}

/// A program to start the core from that leaves the real one free. On Windows a running
/// program can't be replaced, so the core runs from a copy in the temp folder and an update
/// (or a rebuild) can still write the installed file. Each copy is in a new folder of its own
/// that only this user may use: Windows loads libraries from a program's folder, so nothing
/// else may be in it. Copies no core uses any more go.
pub fn runnable_copy(program: &Path) -> io::Result<std::path::PathBuf> {
    if !cfg!(windows) {
        return Ok(program.to_path_buf());
    }
    let base = std::env::temp_dir().join("detour-core");
    std::fs::create_dir_all(&base)?;
    for old in std::fs::read_dir(&base)?.flatten() {
        // One a core still runs from is in use and stays.
        let _ = if old.path().is_dir() { std::fs::remove_dir_all(old.path()) } else { std::fs::remove_file(old.path()) };
    }
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let dir = base.join(format!("{stamp:x}"));
    private_dir(&dir)?;
    let name = program.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "detour".into());
    let copy = dir.join(format!("{name}-core-{stamp:x}.exe"));
    std::fs::copy(program, &copy)?;
    Ok(copy)
}

/// Creates a new folder only this user (and the system) may use, whatever the folder around
/// it lets others do.
#[cfg(windows)]
fn private_dir(dir: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
    use windows_sys::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
    use windows_sys::Win32::Storage::FileSystem::CreateDirectoryW;
    let sid = crate::name::my_sid()?;
    // Full access for this user and the system, passed on to what is created inside; nothing inherited.
    let sddl: Vec<u16> = format!("D:P(A;OICI;FA;;;{sid})(A;OICI;FA;;;SY)").encode_utf16().chain([0]).collect();
    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
    let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    // SAFETY: NUL-terminated strings; the descriptor is freed with LocalFree below.
    unsafe {
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.as_ptr(), SDDL_REVISION_1, &mut sd, std::ptr::null_mut()) == 0 {
            return Err(io::Error::last_os_error());
        }
        let sa = SECURITY_ATTRIBUTES { nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: sd, bInheritHandle: 0 };
        let ok = CreateDirectoryW(wide.as_ptr(), &sa) != 0;
        let err = io::Error::last_os_error();
        LocalFree(sd);
        if ok { Ok(()) } else { Err(err) }
    }
}

#[cfg(not(windows))]
fn private_dir(dir: &Path) -> io::Result<()> {
    std::fs::create_dir(dir)
}

/// Libraries this process loads by name later come from the system's folder only, not from
/// the folder it runs from or the current one (the core runs from a copy in the temp folder).
pub fn system_libraries_only() {
    #[cfg(windows)]
    // SAFETY: a valid flag; it only narrows where later loads look.
    unsafe {
        windows_sys::Win32::System::LibraryLoader::SetDefaultDllDirectories(windows_sys::Win32::System::LibraryLoader::LOAD_LIBRARY_SEARCH_SYSTEM32);
    }
}

/// Where the installers put the window's program. These are the windows a core trusts without
/// the master password (see `detour-daemon`'s `trust`).
pub fn install_places() -> Vec<std::path::PathBuf> {
    use std::path::PathBuf;
    let env = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    if cfg!(windows) {
        [env("LOCALAPPDATA"), env("ProgramFiles")].into_iter().flatten().map(|d| d.join("Detour").join("detour-desktop.exe")).collect()
    } else if cfg!(target_os = "macos") {
        let app = |d: PathBuf| d.join("Detour.app/Contents/MacOS/detour-desktop");
        [Some(PathBuf::from("/Applications")), env("HOME").map(|h| h.join("Applications"))].into_iter().flatten().map(app).collect()
    } else {
        // `/app` is a Flatpak's, read-only in its sandbox.
        ["/usr/bin/detour-desktop", "/usr/local/bin/detour-desktop", "/app/bin/detour-desktop"].into_iter().map(PathBuf::from).collect()
    }
}

/// Starts `<detour> daemon --data-dir <dir>`, telling it where the window's program is
/// (next to `detour`, as installers put them): the core trusts that window.
pub fn start_core(detour: &Path, data_dir: &Path) -> io::Result<()> {
    let mut args: Vec<OsString> = vec!["daemon".into(), "--data-dir".into(), data_dir.as_os_str().to_owned()];
    let app = detour.with_file_name(format!("detour-desktop{}", std::env::consts::EXE_SUFFIX));
    if app.exists() {
        args.extend(["--app".into(), app.into_os_string()]);
    }
    start_process(&runnable_copy(detour)?, &args)
}

/// The core of a vault folder, started with `detour daemon` if it doesn't run yet.
pub async fn connect_or_start(detour: &Path, data_dir: &Path) -> io::Result<Client> {
    connect_or_start_with(data_dir, || start_core(detour, data_dir)).await
}

/// The core of a vault folder, started by `start` if it doesn't run yet.
pub async fn connect_or_start_with(data_dir: &Path, start: impl FnOnce() -> io::Result<()>) -> io::Result<Client> {
    let socket = socket_name(data_dir);
    if let Ok(c) = Client::connect(&socket).await {
        return Ok(c);
    }
    start()?;
    let mut last = io::Error::new(io::ErrorKind::TimedOut, "the Detour core did not start");
    for _ in 0..100 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        match Client::connect(&socket).await {
            Ok(c) => return Ok(c),
            Err(e) => last = e,
        }
    }
    Err(last)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_copys_folder_is_new_and_usable_by_this_user() {
        let dir = std::env::temp_dir().join(format!("detour-private-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        super::private_dir(&dir).unwrap();
        // Something already there is never taken over.
        assert!(super::private_dir(&dir).is_err());
        std::fs::write(dir.join("program"), b"x").unwrap();
        assert_eq!(std::fs::read(dir.join("program")).unwrap(), b"x");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
