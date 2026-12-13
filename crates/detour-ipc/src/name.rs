//! Where the core listens: one socket per vault folder, so a test, a dev build and
//! the installed app never meet, reachable only by the user who runs it.

use std::io;
use std::path::Path;

use interprocess::local_socket::tokio::{Listener, Stream, prelude::*};
use interprocess::local_socket::{ListenerOptions, Name};

/// A short stable name for the vault folder (FNV-1a of its path).
///
/// On Windows a pipe's name is seen by every user of the computer, so another user could take
/// it first; clients check who is on the other end instead (see [`connect`]). The name has no
/// part of its own for the user: a user's id is no secret, so it would not keep the name from
/// being taken, and an older `detour` looking under the old name would start a second core.
pub fn socket_name(data_dir: &Path) -> String {
    let path = data_dir.display().to_string();
    let path = if cfg!(windows) { path.to_lowercase() } else { path };
    let hash = path.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3));
    format!("detour-{hash:016x}")
}

#[cfg(windows)]
fn name(id: &str) -> io::Result<Name<'static>> {
    use interprocess::local_socket::GenericNamespaced;
    id.to_string().to_ns_name::<GenericNamespaced>()
}

/// On Unix the socket is a file in a folder only this user can enter, in the first of [`bases`].
#[cfg(unix)]
fn name_in(bases: &[std::path::PathBuf], id: &str) -> io::Result<Name<'static>> {
    socket_in(&bases[0], id, true)
}

/// Where the socket may be, the folder this process listens in first: `XDG_RUNTIME_DIR`; without
/// it (an AI client may start `detour mcp` with a bare environment), the session's
/// `/run/user/<uid>` when it is this user's own; else the temp folder. A client looks in the
/// others too, so a core started with another environment is found, not started a second time.
#[cfg(unix)]
fn bases() -> Vec<std::path::PathBuf> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    // SAFETY: getuid has no preconditions and cannot fail.
    let uid = unsafe { libc::getuid() };
    let xdg = std::env::var_os("XDG_RUNTIME_DIR").filter(|d| !d.is_empty()).map(std::path::PathBuf::from);
    let run = std::path::PathBuf::from(format!("/run/user/{uid}"));
    let run = std::fs::symlink_metadata(&run).is_ok_and(|m| m.is_dir() && m.uid() == uid && m.permissions().mode() & 0o077 == 0).then_some(run);
    let mut all: Vec<std::path::PathBuf> = Vec::new();
    for base in [xdg, run, Some(std::env::temp_dir())].into_iter().flatten() {
        if !all.contains(&base) {
            all.push(base);
        }
    }
    all
}

/// The socket of `id` under `base`, in this user's private folder there (made with `create`).
#[cfg(unix)]
fn socket_in(base: &Path, id: &str, create: bool) -> io::Result<Name<'static>> {
    use interprocess::local_socket::GenericFilePath;
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    let mut base = base.to_path_buf();
    // In a Flatpak sandbox the runtime folder is each sandbox's own; this one is shared by all of
    // the app's sandboxes (a second window, `flatpak run --command=detour`), so they find one core.
    if let Some(id) = std::env::var_os("FLATPAK_ID").filter(|id| !id.is_empty()) {
        base = base.join("app").join(id);
    }
    // SAFETY: getuid has no preconditions and cannot fail.
    let uid = unsafe { libc::getuid() };
    let dir = base.join(format!("detour-{uid}"));
    if create {
        match std::fs::DirBuilder::new().mode(0o700).create(&dir) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    let meta = std::fs::symlink_metadata(&dir)?;
    if !meta.is_dir() || meta.uid() != uid || meta.permissions().mode() & 0o077 != 0 {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("{} is not this user's private folder", dir.display())));
    }
    dir.join(format!("{id}.sock")).to_fs_name::<GenericFilePath>().map(|n| n.into_owned())
}

/// The core's end of the socket.
pub struct Server(Listener);

impl Server {
    pub async fn accept(&self) -> io::Result<Stream> {
        self.0.accept().await
    }
}

/// Listens on the socket of a vault folder. Fails with `AddrInUse` when another core of this
/// user answers there; a socket file left by one that crashed is replaced. What answers there
/// for another user is no core of ours: then the socket can't be had, and that is the error.
pub async fn listen(id: &str) -> io::Result<Server> {
    #[cfg(unix)]
    return listen_in(&bases(), id).await;
    #[cfg(windows)]
    return listen_with(id, name(id)?).await;
}

/// `listen` with the folders to look in given (tests).
#[cfg(unix)]
async fn listen_in(bases: &[std::path::PathBuf], id: &str) -> io::Result<Server> {
    if connect_in(bases, id).await.is_ok() {
        return Err(io::Error::new(io::ErrorKind::AddrInUse, "another Detour core is running"));
    }
    listen_with(id, name_in(bases, id)?).await
}

async fn listen_with(id: &str, name: Name<'static>) -> io::Result<Server> {
    #[cfg(windows)]
    if connect(id).await.is_ok() {
        return Err(io::Error::new(io::ErrorKind::AddrInUse, "another Detour core is running"));
    }
    #[cfg(unix)]
    let _ = id;
    let opts = ListenerOptions::new().name(name).reclaim_name(true).try_overwrite(true);
    #[cfg(windows)]
    let opts = {
        use interprocess::os::windows::local_socket::ListenerOptionsExt;
        use interprocess::os::windows::security_descriptor::SecurityDescriptor;
        // Only the pipe's owner, this user, may connect.
        let sddl = widestring::U16CString::from_str("D:P(A;;GA;;;OW)").map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
        opts.security_descriptor(SecurityDescriptor::deserialize(&sddl)?)
    };
    // Where the system lets a socket have its own mode; elsewhere (macOS) the 0700 folder
    // around it is what keeps other users out.
    #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "openbsd"))]
    let opts = {
        use interprocess::os::unix::local_socket::ListenerOptionsExt;
        opts.mode(0o600)
    };
    opts.create_tokio().map(Server)
}

/// Connects to the core of a vault folder, and only to one this user runs: whoever is on the
/// other end hears nothing (no master password, no call) until that is checked.
pub(crate) async fn connect(id: &str) -> io::Result<Stream> {
    #[cfg(unix)]
    return connect_in(&bases(), id).await;
    #[cfg(windows)]
    {
        let stream = windows::connect(&format!(r"\\.\pipe\{id}")).await?;
        if windows::server_is_me(&stream) { Ok(stream) } else { Err(not_ours()) }
    }
}

/// `connect` looking in the given folders (tests), the first one made when it isn't there.
#[cfg(unix)]
async fn connect_in(bases: &[std::path::PathBuf], id: &str) -> io::Result<Stream> {
    {
        use interprocess::local_socket::traits::StreamCommon;
        // SAFETY: geteuid has no preconditions and cannot fail.
        let me = unsafe { libc::geteuid() };
        let mut first = None;
        for (i, base) in bases.iter().enumerate() {
            // Only the first folder is made; the others are looked in when they are there.
            let attempt = match socket_in(base, id, i == 0) {
                Ok(name) => Stream::connect(name).await,
                Err(e) => Err(e),
            };
            let result = attempt.and_then(|stream| match stream.peer_creds()?.euid() {
                Some(uid) if uid == me => Ok(stream),
                _ => Err(not_ours()),
            });
            match result {
                Ok(stream) => return Ok(stream),
                Err(e) if first.is_none() => first = Some(e),
                Err(_) => {}
            }
        }
        Err(first.unwrap_or_else(|| io::Error::from(io::ErrorKind::NotFound)))
    }
}

#[cfg(windows)]
pub(crate) use windows::my_sid;

fn not_ours() -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, "the Detour socket is held by a program of another user")
}

#[cfg(windows)]
mod windows {
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::{AsHandle, AsRawHandle, FromRawHandle, OwnedHandle};
    use std::time::Duration;

    use interprocess::local_socket::tokio::Stream;
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_PIPE_BUSY, GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Security::{EqualSid, GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
    use windows_sys::Win32::Storage::FileSystem::{CreateFileW, FILE_FLAG_OVERLAPPED, OPEN_EXISTING, SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT};
    use windows_sys::Win32::System::Pipes::{GetNamedPipeServerProcessId, WaitNamedPipeW};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION};

    /// Opens the pipe as interprocess does, but lets the server know who the client is and no
    /// more: it can't act as this user (SECURITY_IDENTIFICATION).
    pub async fn connect(path: &str) -> io::Result<Stream> {
        let wide: Vec<u16> = std::ffi::OsStr::new(path).encode_wide().chain([0]).collect();
        let mut waited = false;
        loop {
            // SAFETY: a NUL-terminated path; the handle it returns is owned below.
            let h = unsafe { CreateFileW(wide.as_ptr(), GENERIC_READ | GENERIC_WRITE, 0, std::ptr::null(), OPEN_EXISTING, FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION, std::ptr::null_mut()) };
            if h != INVALID_HANDLE_VALUE {
                // SAFETY: a handle just opened, owned by nothing else.
                let owned = unsafe { OwnedHandle::from_raw_handle(h as _) };
                let pipe = interprocess::os::windows::named_pipe::local_socket::tokio::Stream::try_from(owned).map_err(|e| io::Error::other(e.to_string()))?;
                return Ok(Stream::from(pipe));
            }
            let err = io::Error::last_os_error();
            // Every instance is busy with another client: wait a moment for one, once.
            if err.raw_os_error() != Some(ERROR_PIPE_BUSY as i32) || waited {
                return Err(err);
            }
            waited = true;
            let wide = wide.clone();
            // SAFETY: a NUL-terminated path.
            tokio::task::spawn_blocking(move || unsafe { WaitNamedPipeW(wide.as_ptr(), Duration::from_secs(2).as_millis() as u32) }).await.map_err(io::Error::other)?;
        }
    }

    /// Whether the process serving the pipe runs as this user.
    pub fn server_is_me(stream: &Stream) -> bool {
        let Stream::NamedPipe(pipe) = stream;
        let mut pid = 0u32;
        // SAFETY: the pipe's handle, valid while `stream` lives, and a u32 to write to.
        if unsafe { GetNamedPipeServerProcessId(pipe.as_handle().as_raw_handle() as HANDLE, &mut pid) } == 0 {
            return false;
        }
        // SAFETY: a process handle from OpenProcess, closed below.
        let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if process.is_null() {
            return false;
        }
        let theirs = user_of(process);
        // SAFETY: the handle opened above.
        unsafe { CloseHandle(process) };
        // SAFETY: the pseudo-handle of this process needs no closing.
        let mine = user_of(unsafe { GetCurrentProcess() });
        match (theirs, mine) {
            // SAFETY: both buffers hold a TOKEN_USER whose SID points into the same buffer.
            (Some(a), Some(b)) => unsafe { EqualSid((*(a.as_ptr() as *const TOKEN_USER)).User.Sid, (*(b.as_ptr() as *const TOKEN_USER)).User.Sid) != 0 },
            _ => false,
        }
    }

    /// This user's id as text (`S-1-5-21-...`).
    pub fn my_sid() -> io::Result<String> {
        use windows_sys::Win32::Foundation::LocalFree;
        use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
        // SAFETY: the pseudo-handle of this process needs no closing.
        let buf = user_of(unsafe { GetCurrentProcess() }).ok_or_else(io::Error::last_os_error)?;
        let mut text: *mut u16 = std::ptr::null_mut();
        // SAFETY: the buffer holds a TOKEN_USER; the string is freed with LocalFree.
        unsafe {
            if ConvertSidToStringSidW((*(buf.as_ptr() as *const TOKEN_USER)).User.Sid, &mut text) == 0 {
                return Err(io::Error::last_os_error());
            }
            let len = (0..).take_while(|&i| *text.add(i) != 0).count();
            let sid = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
            LocalFree(text.cast());
            Ok(sid)
        }
    }

    /// The TOKEN_USER of a process's token, in a buffer of its own (the SID lives inside it).
    fn user_of(process: HANDLE) -> Option<Vec<u64>> {
        let mut token: HANDLE = std::ptr::null_mut();
        // SAFETY: a process handle and a place for the token handle, closed below.
        if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
            return None;
        }
        let mut len = 0u32;
        // SAFETY: asks for the size only.
        unsafe { GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut len) };
        // u64s keep TOKEN_USER aligned.
        let mut buf = vec![0u64; (len as usize).div_ceil(8).max(1)];
        // SAFETY: a buffer of at least `len` bytes.
        let ok = unsafe { GetTokenInformation(token, TokenUser, buf.as_mut_ptr().cast(), len, &mut len) } != 0;
        // SAFETY: the token opened above.
        unsafe { CloseHandle(token) };
        ok.then_some(buf)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_client_reaches_a_core_of_its_own_user() {
        let id = format!("detour-test-{}", std::process::id());
        let server = listen(&id).await.unwrap();
        let accept = tokio::spawn(async move { server.accept().await.map(|_| ()) });
        let stream = connect(&id).await.expect("a core this user runs is reached");
        accept.await.unwrap().unwrap();
        drop(stream);
    }

    /// A core started with one runtime folder (the window's XDG_RUNTIME_DIR) is found by a client
    /// started with another first (an AI client's bare environment), and no second core starts.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_core_in_another_runtime_folder_is_found_not_started_again() {
        use std::os::unix::fs::DirBuilderExt;
        // Under /tmp, not the system's temporary folder: on macOS that is too long for a socket's path.
        let root = std::path::PathBuf::from(format!("/tmp/dtb-{}", std::process::id()));
        let (window, bare) = (root.join("window"), root.join("bare"));
        for d in [&window, &bare] {
            std::fs::DirBuilder::new().recursive(true).mode(0o700).create(d).unwrap();
        }
        let id = format!("dtb-{}", std::process::id());
        let server = listen_in(std::slice::from_ref(&window), &id).await.unwrap();
        // The core keeps answering while the test runs.
        let core = tokio::spawn(async move {
            while let Ok(stream) = server.accept().await {
                drop(stream);
            }
        });
        let both = [bare.clone(), window.clone()];
        connect_in(&both, &id).await.expect("the core in the other folder is reached");
        assert_eq!(listen_in(&both, &id).await.err().map(|e| e.kind()), Some(io::ErrorKind::AddrInUse));
        core.abort();
        let _ = std::fs::remove_dir_all(&root);
    }
}
