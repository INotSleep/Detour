//! Thin Tauri shell: what belongs to the window (dialogs, other apps, this
//! computer's files) is here; everything else is the Detour core, a process of
//! its own (`detour-daemon`) that this shell starts when needed and forwards to.

#[cfg(target_os = "linux")]
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use detour_core::sftp::{self, FileEntry};
use detour_core::{Error, Result};
use detour_ipc::{Client, StreamItem};
use serde::Serialize;
use serde_json::{Value, json};
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Emitter, Manager, State};

#[cfg(target_os = "linux")]
mod a11y;
mod fonts;
mod webview;

/// Installed from Flathub: the app runs in its sandbox, Flathub updates it, and the
/// programs and config files of the computer around it are out of reach.
fn flatpak_id() -> Option<String> {
    std::env::var("FLATPAK_ID").ok().filter(|id| !id.is_empty())
}

/// How this copy of Detour was packed, as far as replacing it goes.
#[cfg(target_os = "linux")]
#[derive(Clone, Copy, PartialEq, Debug)]
enum Packed {
    Deb,
    Rpm,
    AppImage,
    Other,
}

/// Whether the system's package manager updates this copy, not Detour itself. The updater
/// installs a .deb with dpkg, a .rpm with rpm and writes over the AppImage file, so a package
/// made by others from one of them (Arch's AUR) and a build of someone's own are out of its reach.
#[cfg(target_os = "linux")]
fn system_updates_it(packed: Packed, exe: &Path, appimage: bool, dpkg_files: &Path, rpm_owns: impl Fn(&Path) -> bool) -> bool {
    match packed {
        Packed::Deb => !std::fs::read_to_string(dpkg_files).is_ok_and(|files| files.lines().any(|f| Path::new(f) == exe)),
        Packed::Rpm => !rpm_owns(exe),
        Packed::AppImage => !appimage,
        Packed::Other => true,
    }
}

/// Whether a new version comes with the system's packages, so the window only tells about it.
#[tauri::command]
async fn updated_by_system() -> bool {
    #[cfg(target_os = "linux")]
    {
        use tauri::utils::config::BundleType;
        let packed = match tauri::utils::platform::bundle_type() {
            Some(BundleType::Deb) => Packed::Deb,
            Some(BundleType::Rpm) => Packed::Rpm,
            Some(BundleType::AppImage) => Packed::AppImage,
            _ => Packed::Other,
        };
        let Ok(exe) = std::env::current_exe() else { return true };
        let appimage = std::env::var_os("APPIMAGE").is_some_and(|p| !p.is_empty());
        let rpm_owns = |exe: &Path| std::process::Command::new("rpm").arg("-qf").arg(exe).output().is_ok_and(|o| o.status.success());
        tauri::async_runtime::spawn_blocking(move || system_updates_it(packed, &exe, appimage, Path::new("/var/lib/dpkg/info/detour.list"), rpm_owns))
            .await
            .unwrap_or(true)
    }
    #[cfg(not(target_os = "linux"))]
    false
}

/// The connection to the core, made on first use and again after the core went away.
struct Core {
    data_dir: PathBuf,
    link: tokio::sync::Mutex<Option<Link>>,
}

#[derive(Clone)]
struct Link {
    client: Client,
    /// This window's connection id: events it caused itself are not sent back to it.
    me: u64,
    /// The version of the core it reaches, which can be older than the window's.
    version: String,
    /// The core knows this window as Detour's own. One that doesn't may be any program's, so
    /// it is never told the master password (see `core_call`).
    trusted: bool,
}

/// What the core says about this window.
async fn trusts_me(client: &Client) -> bool {
    client.call("vault_status", json!({})).await.ok().and_then(|s| s["trusted"].as_bool()).unwrap_or(false)
}

/// Methods that carry the master password.
const MASTER_PASSWORD: &[&str] = &["vault_unlock", "vault_create", "trust_with_password", "vault_change_master_password"];

/// Whether a core runs nothing (no sessions, no tunnels), so it can make way for this window's
/// version. A core that doesn't trust the window yet (started without it) won't list them:
/// then its own rule decides, as it stops for such a client only when it holds nothing.
async fn runs_nothing(client: &Client) -> bool {
    match (client.call("sessions_list", json!({})).await, client.call("tunnels_status", json!({})).await) {
        (Ok(s), Ok(t)) => s.as_array().is_some_and(|l| l.is_empty()) && t.as_array().is_some_and(|l| l.is_empty()),
        _ => true,
    }
}

/// Asks the core to stop and waits until it has: false if it won't.
async fn stop_core(client: &Client, reason: &str) -> bool {
    if client.call("quit", json!({ "reason": reason })).await.is_err() {
        return false;
    }
    tokio::time::timeout(std::time::Duration::from_secs(5), client.closed()).await.is_ok()
}

impl Core {
    async fn link<R: tauri::Runtime>(&self, app: &tauri::AppHandle<R>) -> std::result::Result<Link, Value> {
        let mut link = self.link.lock().await;
        if let Some(l) = link.as_ref().filter(|l| !l.client.is_closed()) {
            return Ok(l.clone());
        }
        let start = || detour_ipc::connect_or_start_with(&self.data_dir, || start_core(&self.data_dir));
        let io = |e: std::io::Error| json!({ "kind": "io", "message": e.to_string() });
        let mut client = start().await.map_err(io)?;
        let mut hello = client.call("hello", json!({ "client": "desktop", "asks": true })).await?;
        // A core of another version (the app was just updated, or rebuilt, or the core was started
        // by another `detour`) is replaced when nothing runs in it; otherwise the window says so
        // and offers to restart it (`core_restart`).
        let other = hello["coreVersion"] != json!(detour_core::VERSION) || hello["protocol"] != json!(detour_ipc::PROTOCOL);
        if other && runs_nothing(&client).await && stop_core(&client, &format!("replaced by the window of {}", detour_core::VERSION)).await {
            client = start().await.map_err(io)?;
            hello = client.call("hello", json!({ "client": "desktop", "asks": true })).await?;
        }
        // A core that doesn't know this window (another program started it, with no window or
        // another one) makes way for this window's own when it holds nothing.
        let mut trusted = trusts_me(&client).await;
        if !trusted && runs_nothing(&client).await && stop_core(&client, "replaced by the window it didn't know").await {
            client = start().await.map_err(io)?;
            hello = client.call("hello", json!({ "client": "desktop", "asks": true })).await?;
            trusted = trusts_me(&client).await;
        }
        let me = hello["connId"].as_u64().unwrap_or(0);
        // The core's events reach the webview, except those this window caused.
        let mut events = client.events();
        let (app2, c2) = (app.clone(), client.clone());
        tauri::async_runtime::spawn(async move {
            loop {
                tokio::select! {
                    ev = events.recv() => match ev {
                        Ok(ev) if ev.data.get("by").and_then(Value::as_u64) == Some(me) => {}
                        Ok(ev) => { let _ = app2.emit("core-event", json!({ "name": ev.name, "data": ev.data })); }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                        Err(_) => break,
                    },
                    _ = c2.closed() => break,
                }
            }
            let _ = app2.emit("core-event", json!({ "name": "disconnected", "data": null }));
            // Started in the tray for a core and never opened: it goes with that core.
            if app2.try_state::<TrayOnly>().is_some_and(|t| t.0.load(Ordering::Relaxed)) {
                app2.exit(0);
            }
        });
        let version = hello["coreVersion"].as_str().unwrap_or_default().to_string();
        let l = Link { client, me, version, trusted };
        *link = Some(l.clone());
        Ok(l)
    }
}

/// The AppImage this window runs from: its mount ends with the window, so the core starts it
/// again. Only when this program is inside the AppImage's mount (`APPDIR`), not because the
/// environment says so.
fn appimage() -> Option<PathBuf> {
    let image = std::env::var_os("APPIMAGE").filter(|v| !v.is_empty())?;
    let mount = std::fs::canonicalize(std::env::var_os("APPDIR").filter(|v| !v.is_empty())?).ok()?;
    let me = std::fs::canonicalize(std::env::current_exe().ok()?).ok()?;
    me.starts_with(&mount).then(|| PathBuf::from(image))
}

/// Starts the core from this very program (`detour-desktop --core`), so the window works
/// without the command line installed.
fn start_core(data_dir: &std::path::Path) -> std::io::Result<()> {
    let exe = match appimage() {
        Some(p) => p,
        None => detour_ipc::runnable_copy(&std::env::current_exe()?)?,
    };
    // The core trusts the window when it is this program, not the copy it runs from.
    let app = std::env::current_exe()?;
    detour_ipc::start_process(&exe, &["--core".into(), "--data-dir".into(), data_dir.as_os_str().to_owned(), "--app".into(), app.into_os_string()])
}

/// Runs the core instead of the window when started with `--core [--data-dir DIR]`.
pub fn run_core_if_asked() -> bool {
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    if args.first().is_none_or(|a| a != "--core") {
        return false;
    }
    detour_ipc::system_libraries_only();
    let after = |flag: &str| args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).map(PathBuf::from);
    let dir = after("--data-dir").unwrap_or_else(data_dir);
    detour_core::logfile::catch_crashes(&dir, true);
    let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
    let _ = rt.block_on(detour_daemon::run(&dir, after("--app")));
    true
}

/// Calls a method of the core with the arguments the UI gives it.
#[tauri::command]
async fn core_call<R: tauri::Runtime>(app: tauri::AppHandle<R>, core: State<'_, Arc<Core>>, method: String, params: Value) -> std::result::Result<Value, Value> {
    let link = core.link(&app).await?;
    if !link.trusted && MASTER_PASSWORD.contains(&method.as_str()) {
        return Err(json!({ "kind": "coreUnknown" }));
    }
    link.client.call(&method, params).await
}

/// Calls a method that streams: what the stream carries goes to `channel` (raw bytes
/// as they are, JSON as JSON). A terminal's stream lasts until the session closes,
/// a transfer's until the call returns.
#[tauri::command]
async fn core_stream<R: tauri::Runtime>(app: tauri::AppHandle<R>, core: State<'_, Arc<Core>>, method: String, mut params: Value, channel: Channel<InvokeResponseBody>) -> std::result::Result<Value, Value> {
    let link = core.link(&app).await?;
    let (stream, mut rx) = link.client.stream();
    params["stream"] = json!(stream);
    let lasting = method == "session_open" || method == "session_attach";
    let client = link.client.clone();
    let session = params["sessionId"].clone();
    let forward = tauri::async_runtime::spawn(async move {
        let mut ended = false;
        while let Some(item) = rx.recv().await {
            let (sent, end) = match item {
                StreamItem::Data(bytes) => (channel.send(InvokeResponseBody::Raw(bytes)), false),
                StreamItem::Json(v) => (channel.send(InvokeResponseBody::Json(v.to_string())), v.get("closed").is_some()),
            };
            if end {
                ended = true;
                break;
            }
            // The webview stopped listening (the tab is gone): the core stops sending.
            if sent.is_err() {
                if !session.is_null() {
                    let _ = client.call("session_detach", json!({ "sessionId": session, "stream": stream })).await;
                }
                ended = true;
                break;
            }
        }
        // The core went away mid-session: the terminal hears that it closed.
        if !ended && lasting {
            let _ = channel.send(InvokeResponseBody::Json(json!({ "closed": true, "exitStatus": null }).to_string()));
        }
        client.drop_stream(stream);
    });
    let result = link.client.call(&method, params).await;
    if !lasting || result.is_err() {
        forward.abort();
        link.client.drop_stream(stream);
    }
    result
}

/// This window's connection id to the core.
#[tauri::command]
async fn core_me<R: tauri::Runtime>(app: tauri::AppHandle<R>, core: State<'_, Arc<Core>>) -> std::result::Result<u64, Value> {
    Ok(core.link(&app).await?.me)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CoreInfo {
    core_version: &'static str,
    os: &'static str,
    /// The version of the core that runs, when there is one: older than the window's until it restarts.
    running_version: Option<String>,
}

#[tauri::command]
async fn core_info<R: tauri::Runtime>(app: tauri::AppHandle<R>, core: State<'_, Arc<Core>>) -> std::result::Result<CoreInfo, Value> {
    let running_version = core.link(&app).await.ok().map(|l| l.version);
    Ok(CoreInfo { core_version: detour_core::VERSION, os: std::env::consts::OS, running_version })
}

/// Stops the core that runs (its sessions and tunnels end) and starts this window's version.
#[tauri::command]
async fn core_restart<R: tauri::Runtime>(app: tauri::AppHandle<R>, core: State<'_, Arc<Core>>) -> std::result::Result<(), Value> {
    let link = core.link(&app).await?;
    if !stop_core(&link.client, &format!("restarted from the window of {}", detour_core::VERSION)).await {
        // A core that doesn't know this window stops for it only when no other program uses it.
        return Err(json!({ "kind": if link.trusted { "notTrusted" } else { "coreBusy" } }));
    }
    core.link(&app).await.map(|_| ())
}

/// Writes a file the user picked in the native save dialog (which asked before replacing one):
/// keys, recovery keys, an ssh config. Only this user may read it, whatever was there before.
#[tauri::command]
fn write_text_file(path: String, contents: String) -> std::result::Result<(), String> {
    detour_core::localfs::write_private(std::path::Path::new(&path), contents.as_bytes()).map_err(|e| e.to_string())
}

/// Opens a link a server wrote in a terminal (OSC 8), after the person said so in the window:
/// a web address only, never a file or another app's scheme.
#[tauri::command]
fn open_web_link(url: String) -> Result<()> {
    let scheme = url.split_once("://").map(|(s, _)| s.to_ascii_lowercase());
    let web = matches!(scheme.as_deref(), Some("https" | "http")) && !url.chars().any(|c| c.is_whitespace() || detour_core::valid::is_hidden(c));
    if !web {
        return Err(Error::Forbidden);
    }
    tauri_plugin_opener::open_url(&url, None::<&str>).map_err(|e| Error::Io { message: e.to_string() })
}

/* ---------- opening files in other apps ---------- */

/// Opens a file on this computer with the app the system uses for it.
#[tauri::command]
fn open_local(path: String) -> Result<()> {
    tauri_plugin_opener::open_path(&path, None::<&str>).map_err(|e| Error::Io { message: e.to_string() })
}

/// A program that can edit files, as this computer has it.
#[derive(Serialize)]
struct Editor {
    name: String,
    /// The program, or on macOS the app bundle.
    path: String,
}

/// Editors installed here, the common ones in their usual places.
#[tauri::command]
fn editors() -> Vec<Editor> {
    // A sandbox can't start the computer's programs: files open through the system's chooser.
    if flatpak_id().is_some() {
        return Vec::new();
    }
    let mut found: Vec<(&str, std::path::PathBuf)> = Vec::new();
    #[cfg(windows)]
    {
        let env = |k: &str| std::env::var_os(k).map(std::path::PathBuf::from);
        let (local, pf, pf86, win) = (env("LOCALAPPDATA"), env("ProgramFiles"), env("ProgramFiles(x86)"), env("SystemRoot"));
        let under = |base: &Option<std::path::PathBuf>, rel: &str| base.as_ref().map(|b| b.join(rel));
        let candidates = [
            ("VS Code", under(&local, r"Programs\Microsoft VS Code\Code.exe")),
            ("VS Code", under(&pf, r"Microsoft VS Code\Code.exe")),
            ("Cursor", under(&local, r"Programs\cursor\Cursor.exe")),
            ("Notepad++", under(&pf, r"Notepad++\notepad++.exe")),
            ("Notepad++", under(&pf86, r"Notepad++\notepad++.exe")),
            ("Sublime Text", under(&pf, r"Sublime Text\sublime_text.exe")),
            ("Notepad", under(&win, r"System32\notepad.exe")),
        ];
        for (name, path) in candidates {
            if let Some(p) = path.filter(|p| p.is_file()) {
                found.push((name, p));
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        for (name, app) in [
            ("VS Code", "/Applications/Visual Studio Code.app"),
            ("Cursor", "/Applications/Cursor.app"),
            ("Sublime Text", "/Applications/Sublime Text.app"),
            ("BBEdit", "/Applications/BBEdit.app"),
            ("TextEdit", "/System/Applications/TextEdit.app"),
        ] {
            if std::path::Path::new(app).exists() {
                found.push((name, app.into()));
            }
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let dirs: Vec<std::path::PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
        for (name, bin) in [("VS Code", "code"), ("Cursor", "cursor"), ("Sublime Text", "subl"), ("Kate", "kate"), ("Text Editor", "gnome-text-editor"), ("gedit", "gedit"), ("Mousepad", "mousepad")] {
            if let Some(p) = dirs.iter().map(|d| d.join(bin)).find(|p| p.is_file()) {
                found.push((name, p));
            }
        }
    }
    let mut out: Vec<Editor> = Vec::new();
    for (name, path) in found {
        if !out.iter().any(|e| e.name == name) {
            out.push(Editor { name: name.into(), path: path.display().to_string() });
        }
    }
    out
}

/// Opens a file on this computer in a given program.
#[tauri::command]
fn open_with(path: String, program: String) -> Result<()> {
    if flatpak_id().is_some() {
        return Err(Error::Forbidden);
    }
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = std::process::Command::new("open");
        c.arg("-a").arg(&program);
        c
    };
    #[cfg(not(target_os = "macos"))]
    let mut cmd = std::process::Command::new(&program);
    cmd.arg(&path).spawn().map(|_| ()).map_err(|e| Error::Io { message: format!("{program}: {e}") })
}

/* ---------- copies of a server's files being edited here ---------- */

/// A server's file name as this computer offers it to the person: one plain name that shows as
/// what it is (`untrusted::plain_name_from`), for a download's suggested name.
#[tauri::command]
fn plain_name(name: String) -> String {
    detour_core::untrusted::plain_name_from(&name)
}

/// The folder copies being edited are kept in, only this user's. Not the shared /tmp: other
/// users could read the copies there, or put something in their place to be sent back.
fn edit_base() -> Result<PathBuf> {
    let env = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    // A sandbox's temp folder is its own: the app that edits the copy (outside) gets it from the
    // app's cache folder, which the computer sees at the same path.
    let base = if flatpak_id().is_some() {
        env("XDG_CACHE_HOME").unwrap_or_else(std::env::temp_dir)
    } else if cfg!(all(unix, not(target_os = "macos"))) {
        env("XDG_RUNTIME_DIR").or_else(|| env("XDG_CACHE_HOME")).or_else(|| env("HOME").map(|h| h.join(".cache"))).unwrap_or_else(std::env::temp_dir)
    } else {
        // Each user's own on Windows and macOS.
        std::env::temp_dir()
    };
    let dir = base.join("detour-edit");
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        std::fs::create_dir_all(&base)?;
        match detour_core::localfs::new_private_dir(&dir) {
            Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(e.into()),
            _ => {}
        }
        let meta = std::fs::symlink_metadata(&dir)?;
        // SAFETY: getuid has no preconditions and cannot fail.
        if !meta.is_dir() || meta.uid() != unsafe { libc::getuid() } {
            return Err(Error::Io { message: format!("{} is not this user's own folder", dir.display()) });
        }
        if meta.permissions().mode() & 0o077 != 0 {
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
        }
    }
    #[cfg(not(unix))]
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// How long a copy left behind (the app closed while it was edited) is kept.
const EDIT_COPIES_KEPT: std::time::Duration = std::time::Duration::from_secs(7 * 24 * 3600);

/// A fresh place for the copy of a server's file being edited, in a folder of its own.
#[tauri::command]
fn edit_copy_path(name: String) -> Result<String> {
    let base = edit_base()?;
    for old in std::fs::read_dir(&base)?.flatten() {
        if old.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|age| age > EDIT_COPIES_KEPT)) {
            let _ = std::fs::remove_dir_all(old.path());
        }
    }
    let dir = base.join(detour_core::new_id());
    detour_core::localfs::new_private_dir(&dir)?;
    Ok(dir.join(detour_core::untrusted::plain_name_from(&name)).display().to_string())
}

/// A copy from `edit_copy_path`: inside its folder, one level down, and a file itself, not a
/// link to somewhere else.
fn edit_copy(path: &str) -> Option<PathBuf> {
    let path = PathBuf::from(path);
    let base = std::fs::canonicalize(edit_base().ok()?).ok()?;
    let dir = std::fs::canonicalize(path.parent()?).ok()?;
    (dir.parent() == Some(base.as_path()) && std::fs::symlink_metadata(&path).ok()?.file_type().is_file()).then_some(path)
}

/// When a copy being edited last changed (Unix ms); None once it is gone or is no longer a
/// plain file in its place, which then is not sent back.
#[tauri::command]
fn edit_copy_modified(path: String) -> Option<i64> {
    let path = edit_copy(&path)?;
    let t = std::fs::symlink_metadata(path).and_then(|m| m.modified()).ok()?;
    t.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_millis() as i64)
}

/// Removes a copy that is done with (its file browser closed) and its folder.
#[tauri::command]
fn edit_copy_done(path: String) {
    if let Some(dir) = edit_copy(&path).and_then(|p| p.parent().map(PathBuf::from)) {
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// Marks a file, or the files of a folder, as come from another computer, as browsers mark
/// downloads: Windows and macOS then ask before running it. Links are not followed.
#[tauri::command]
fn mark_downloaded(path: String) {
    fn mark(path: &std::path::Path, depth: usize) {
        let Ok(meta) = std::fs::symlink_metadata(path) else { return };
        if meta.is_dir() && depth < 64 {
            for e in std::fs::read_dir(path).into_iter().flatten().flatten() {
                mark(&e.path(), depth + 1);
            }
        } else if meta.is_file() {
            from_internet(path);
        }
    }
    mark(std::path::Path::new(&path), 0);
    // A copy to edit is only this user's, as its folder is.
    #[cfg(unix)]
    if let Some(copy) = edit_copy(&path) {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(copy, std::fs::Permissions::from_mode(0o600));
    }
}

#[cfg(windows)]
fn from_internet(path: &std::path::Path) {
    let mut stream = path.as_os_str().to_owned();
    stream.push(":Zone.Identifier");
    let _ = std::fs::write(PathBuf::from(stream), "[ZoneTransfer]\r\nZoneId=3\r\n");
}

#[cfg(target_os = "macos")]
fn from_internet(path: &std::path::Path) {
    use std::os::unix::ffi::OsStrExt;
    let Ok(file) = std::ffi::CString::new(path.as_os_str().as_bytes()) else { return };
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    // The mark browsers give a download: Gatekeeper checks the file when it is first opened.
    let value = format!("0081;{secs:x};Detour;");
    // SAFETY: NUL-terminated strings and a buffer with its length, as setxattr takes them.
    unsafe {
        libc::setxattr(file.as_ptr(), c"com.apple.quarantine".as_ptr(), value.as_ptr().cast(), value.len(), 0, libc::XATTR_NOFOLLOW);
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
fn from_internet(_: &std::path::Path) {}

/// This person's home folder, where the side for this computer starts.
#[tauri::command]
fn local_home() -> String {
    sftp::local_home()
}

/// A folder on this computer; "" lists the drives.
#[tauri::command]
async fn local_list(path: String) -> Result<Vec<FileEntry>> {
    tauri::async_runtime::spawn_blocking(move || sftp::local_list(&path)).await.map_err(|e| Error::Internal { message: e.to_string() })?
}

#[tauri::command]
fn local_mkdir(path: String) -> Result<()> {
    Ok(std::fs::create_dir(path)?)
}

/// Moves files and folders on this computer to the system's trash (Recycle Bin), where they can be restored.
#[tauri::command]
async fn local_trash(paths: Vec<String>) -> Result<()> {
    tauri::async_runtime::spawn_blocking(move || trash::delete_all(&paths).map_err(|e| Error::Internal { message: e.to_string() }))
        .await
        .map_err(|e| Error::Internal { message: e.to_string() })?
}

/* ---------- Detour in AI clients ---------- */

/// The command line next to the app, as installers put it: what AI clients start (`detour mcp`).
fn cli_beside() -> Option<PathBuf> {
    let cli = std::env::current_exe().ok()?.with_file_name(format!("detour{}", std::env::consts::EXE_SUFFIX));
    cli.is_file().then_some(cli)
}

/// The MCP server as AI clients start it: the command line beside the app, or from Flathub
/// `flatpak run --command=detour <app id> mcp` (the sandbox's paths mean nothing outside it).
/// None without the command line.
fn mcp_server(core: &Core) -> Option<detour_core::mcp_clients::Server> {
    // A vault folder of its own goes with it: the client won't have $DETOUR_DATA_DIR.
    let own = (core.data_dir != detour_core::store::Store::default_dir()).then_some(core.data_dir.as_path());
    if let Some(id) = flatpak_id() {
        let mut server = detour_core::mcp_clients::Server::new("flatpak".into(), own);
        server.args.splice(0..0, ["run".to_string(), "--command=detour".into(), id]);
        return Some(server);
    }
    cli_beside().map(|cli| detour_core::mcp_clients::Server::new(cli, own))
}

fn home_dirs() -> Result<detour_core::mcp_clients::Dirs> {
    detour_core::mcp_clients::Dirs::of_user().ok_or_else(|| Error::NotFound { what: "home directory".into() })
}

/// The AI clients on this computer and whether they have Detour; none without the command line.
#[tauri::command]
async fn mcp_clients(core: State<'_, Arc<Core>>) -> Result<Vec<detour_core::mcp_clients::ClientState>> {
    let Some(server) = mcp_server(&core) else { return Ok(Vec::new()) };
    let dirs = home_dirs()?;
    tauri::async_runtime::spawn_blocking(move || detour_core::mcp_clients::clients(&dirs, &server).into_iter().filter(|c| c.installed).collect())
        .await
        .map_err(|e| Error::Internal { message: e.to_string() })
}

/// Adds Detour to an AI client, or takes it out.
#[tauri::command]
async fn mcp_client_set(core: State<'_, Arc<Core>>, id: String, on: bool) -> Result<()> {
    let server = mcp_server(&core).ok_or_else(|| Error::NotFound { what: "detour".into() })?;
    let dirs = home_dirs()?;
    tauri::async_runtime::spawn_blocking(move || if on { detour_core::mcp_clients::add(&dirs, &id, &server, true) } else { detour_core::mcp_clients::remove(&dirs, &id, true).map(|_| ()) })
        .await
        .map_err(|e| Error::Internal { message: e.to_string() })?
}

/// Puts an agent's token (its access made ahead) into an AI client's config of the MCP server.
#[tauri::command]
async fn mcp_client_token(core: State<'_, Arc<Core>>, id: String, token: String) -> Result<()> {
    let server = mcp_server(&core).ok_or_else(|| Error::NotFound { what: "detour".into() })?;
    let dirs = home_dirs()?;
    tauri::async_runtime::spawn_blocking(move || detour_core::mcp_clients::add_token(&dirs, &id, &server, true, &token))
        .await
        .map_err(|e| Error::Internal { message: e.to_string() })?
}

/* ---------- the command line on the PATH (macOS, Flathub) ---------- */

/// Where macOS gets `detour` from: the app bundle holds it, a link here puts it on the PATH.
#[cfg(target_os = "macos")]
const CLI_LINK: &str = "/usr/local/bin/detour";

/// From Flathub `detour` is a script in ~/.local/bin that runs the command line in the app's sandbox.
fn cli_wrapper(id: &str) -> Option<(PathBuf, String)> {
    let home = detour_core::mcp_clients::Dirs::of_user()?.home;
    let text = format!("#!/bin/sh
# Detour's command line, from its Flatpak (put here by the app).
exec flatpak run --command=detour {id} \"$@\"
");
    Some((home.join(".local").join("bin").join("detour"), text))
}

/// Whether `detour` can be put on the PATH from here (macOS, Flathub: installers elsewhere do it), and is.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CliStatus {
    can_install: bool,
    installed: bool,
}

#[tauri::command]
fn cli_status() -> CliStatus {
    if let Some((path, text)) = flatpak_id().and_then(|id| cli_wrapper(&id)) {
        return CliStatus { can_install: true, installed: std::fs::read_to_string(path).is_ok_and(|t| t == text) };
    }
    #[cfg(target_os = "macos")]
    if let Some(cli) = cli_beside() {
        let installed = std::fs::canonicalize(CLI_LINK).ok() == std::fs::canonicalize(&cli).ok();
        return CliStatus { can_install: true, installed };
    }
    CliStatus { can_install: false, installed: false }
}

/// Links `detour` into /usr/local/bin, asking for the administrator password as macOS does.
#[tauri::command]
async fn cli_install() -> Result<()> {
    if let Some(id) = flatpak_id() {
        let (path, text) = cli_wrapper(&id).ok_or_else(|| Error::NotFound { what: "home directory".into() })?;
        // Another `detour` there is the person's own: it stays.
        if std::fs::read_to_string(&path).is_ok_and(|t| t != text) || (path.exists() && std::fs::read_to_string(&path).is_err()) {
            return Err(Error::Io { message: format!("{}: {}", path.display(), std::io::Error::from(std::io::ErrorKind::AlreadyExists)) });
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&path, text)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))?;
        }
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    {
        let cli = cli_beside().ok_or_else(|| Error::NotFound { what: "detour".into() })?;
        let quote = |s: &str| format!("'{}'", s.replace('\'', "'\\''"));
        let shell = format!("mkdir -p /usr/local/bin && ln -sf {} {}", quote(&cli.display().to_string()), quote(CLI_LINK));
        let script = format!("do shell script \"{}\" with administrator privileges", shell.replace('\\', "\\\\").replace('"', "\\\""));
        let out = tauri::async_runtime::spawn_blocking(move || std::process::Command::new("osascript").args(["-e", &script]).output())
            .await
            .map_err(|e| Error::Internal { message: e.to_string() })??;
        if !out.status.success() {
            // Cancelled in the password dialog, or refused.
            return Err(Error::Cancelled);
        }
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    Err(Error::Forbidden)
}

/* ---------- the tray ---------- */

/// The window hides to the tray instead of closing while the core holds something
/// (the vault unlocked, sessions, tunnels): the window says so with `tray_set`.
#[derive(Default)]
struct Keep(AtomicBool);

/// What the window's close button does, as the person chose (`tray_set`): `HIDE` as `Keep`
/// says, `QUIT` ends the core and the app, `ASK` lets the window ask first (sessions or
/// tunnels would end).
#[derive(Default)]
struct OnClose(std::sync::atomic::AtomicU8);
const HIDE: u8 = 0;
const QUIT: u8 = 1;
const ASK: u8 = 2;

/// Started with `--tray` (by a core the command line or an agent started) and not opened yet.
struct TrayOnly(AtomicBool);

/// What the tray says, in the window's language (texts live with the UI's, see `src/i18n`).
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct TrayTexts {
    tooltip: String,
    status: String,
    open: String,
    /// None while the vault is locked.
    lock: Option<String>,
    quit: String,
    keep: bool,
    /// "hide" (or none), "quit" or "ask": see `OnClose`.
    #[serde(default)]
    close: Option<String>,
}

const TRAY: &str = "main";

fn show_window<R: tauri::Runtime>(app: &tauri::AppHandle<R>) {
    if let Some(t) = app.try_state::<TrayOnly>() {
        t.0.store(false, Ordering::Relaxed);
    }
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

/// The tray's menu and tooltip as the window has them now.
#[tauri::command]
fn tray_set<R: tauri::Runtime>(app: tauri::AppHandle<R>, keep: State<'_, Keep>, on_close: State<'_, OnClose>, texts: TrayTexts) -> std::result::Result<(), String> {
    keep.0.store(texts.keep, Ordering::Relaxed);
    on_close.0.store(
        match texts.close.as_deref() {
            Some("quit") => QUIT,
            Some("ask") => ASK,
            _ => HIDE,
        },
        Ordering::Relaxed,
    );
    let Some(tray) = app.tray_by_id(TRAY) else { return Ok(()) };
    let e = |e: tauri::Error| e.to_string();
    let status = MenuItem::with_id(&app, "status", &texts.status, false, None::<&str>).map_err(e)?;
    let open = MenuItem::with_id(&app, "open", &texts.open, true, None::<&str>).map_err(e)?;
    let lock = texts.lock.as_ref().map(|l| MenuItem::with_id(&app, "lock", l, true, None::<&str>)).transpose().map_err(e)?;
    let quit = MenuItem::with_id(&app, "quit", &texts.quit, true, None::<&str>).map_err(e)?;
    let sep = || PredefinedMenuItem::separator(&app).map_err(e);
    let (s1, s2) = (sep()?, sep()?);
    let mut items: Vec<&dyn tauri::menu::IsMenuItem<R>> = vec![&status, &s1, &open];
    if let Some(l) = &lock {
        items.push(l);
    }
    items.extend([&s2 as &dyn tauri::menu::IsMenuItem<R>, &quit]);
    tray.set_menu(Some(Menu::with_items(&app, &items).map_err(e)?)).map_err(e)?;
    tray.set_tooltip(Some(&texts.tooltip)).map_err(e)
}

/// Ends the core (its sessions and tunnels with it), then the app.
fn quit_all<R: tauri::Runtime>(app: tauri::AppHandle<R>, reason: &'static str) {
    tauri::async_runtime::spawn(async move {
        let core = app.state::<Arc<Core>>().inner().clone();
        if let Ok(link) = core.link(&app).await {
            let _ = link.client.call("quit", json!({ "reason": reason })).await;
        }
        detour_core::logfile::stop(reason);
        app.exit(0);
    });
}

/// The person said yes to quitting from the window (its close button, see `OnClose`).
#[tauri::command]
fn app_quit<R: tauri::Runtime>(app: tauri::AppHandle<R>) {
    quit_all(app, "Quit from the window");
}

/// An agent or a terminal waits for an answer in the window: it comes out of the tray and asks
/// for attention (the taskbar flashes), but doesn't take the keyboard from what the person is
/// typing in, where a key meant for that would answer the question.
#[tauri::command]
fn window_attention<R: tauri::Runtime>(app: tauri::AppHandle<R>) {
    if let Some(t) = app.try_state::<TrayOnly>() {
        t.0.store(false, Ordering::Relaxed);
    }
    if let Some(w) = app.get_webview_window("main") {
        if !w.is_visible().unwrap_or(true) {
            let _ = w.show();
        }
        if !w.is_focused().unwrap_or(false) {
            let _ = w.request_user_attention(Some(tauri::UserAttentionType::Critical));
        }
    }
}

/// The tray icon, when this system has a tray; the menu comes from the window (`tray_set`).
fn tray<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> tauri::Result<()> {
    let mut b = TrayIconBuilder::with_id(TRAY).tooltip("Detour").show_menu_on_left_click(false);
    // The tray (outside the sandbox) reads the icon from a file: one in a folder it sees too.
    #[cfg(target_os = "linux")]
    if let (Some(id), Some(run)) = (flatpak_id(), std::env::var_os("XDG_RUNTIME_DIR")) {
        b = b.temp_dir_path(PathBuf::from(run).join("app").join(id).join("tray-icon"));
    }
    if let Some(icon) = app.default_window_icon() {
        b = b.icon(icon.clone());
    }
    b.on_tray_icon_event(|tray, e| {
        if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
            show_window(tray.app_handle());
        }
    })
    .on_menu_event(|app, e| match e.id().as_ref() {
        "open" => show_window(app),
        "lock" => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                let core = app.state::<Arc<Core>>().inner().clone();
                if let Ok(link) = core.link(&app).await {
                    let _ = link.client.call("vault_lock", json!({ "reason": "Lock in the tray" })).await;
                }
            });
        }
        // Quitting ends the core and its sessions, then the app.
        "quit" => quit_all(app.clone(), "Quit in the tray"),
        _ => {}
    })
    .build(app)?;
    Ok(())
}

/// `DETOUR_DATA_DIR` overrides where the vault lives (tests, portable installs).
fn data_dir() -> PathBuf {
    std::env::var_os("DETOUR_DATA_DIR").map(Into::into).unwrap_or_else(detour_core::store::Store::default_dir)
}

/// The app's commands and state, shared by the real window and the IPC tests.
#[doc(hidden)]
pub fn builder<R: tauri::Runtime>(builder: tauri::Builder<R>, data_dir: PathBuf) -> tauri::Builder<R> {
    builder
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_opener::init())
        .manage(Arc::new(Core { data_dir, link: tokio::sync::Mutex::new(None) }))
        .manage(Keep::default())
        .manage(OnClose::default())
        .invoke_handler(tauri::generate_handler![
            core_call,
            core_stream,
            core_me,
            core_info,
            write_text_file,
            local_home,
            local_list,
            local_mkdir,
            local_trash,
            open_local,
            editors,
            fonts::terminal_fonts,
            open_with,
            edit_copy_path,
            edit_copy_modified,
            edit_copy_done,
            plain_name,
            mark_downloaded,
            mcp_clients,
            mcp_client_set,
            mcp_client_token,
            tray_set,
            app_quit,
            window_attention,
            open_web_link,
            cli_status,
            cli_install,
            webview::window_failure,
            core_restart,
            updated_by_system,
        ])
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    detour_core::logfile::init(&data_dir(), "app");
    detour_core::logfile::catch_crashes(&data_dir(), false);
    #[cfg(target_os = "linux")]
    a11y::prepare();
    let mut app = tauri::Builder::default();
    let tray_only = std::env::args_os().any(|a| a == "--tray");
    // Started again, Detour comes forward instead of opening a second window. A vault folder
    // of its own (tests, a portable copy) is another Detour and may run beside it.
    if std::env::var_os("DETOUR_DATA_DIR").is_none() {
        let mut single = tauri_plugin_single_instance::Builder::new().callback(|app, _, _| show_window(app));
        // On Linux the first Detour is found on D-Bus; a sandbox may own only names under its app ID.
        if let Some(id) = flatpak_id() {
            single = single.dbus_id(id);
        }
        app = app.plugin(single.build());
    }
    // The updater reads its key and address from tauri.conf.json, which test builds don't have.
    // The Flatpak has no updater: the next release's bundle is installed over it.
    if flatpak_id().is_none() {
        app = app.plugin(tauri_plugin_updater::Builder::new().build());
    }
    builder(app, data_dir())
        .manage(TrayOnly(AtomicBool::new(tray_only)))
        .manage(webview::Failure::from_env())
        .setup(move |app| {
            // Here, not at the start: a second Detour has handed over to the first and gone by now.
            let webview = tauri::webview_version().unwrap_or_else(|_| "unknown".into());
            let os = format!("{} {}", std::env::consts::OS, std::env::consts::ARCH);
            detour_core::logfile::start(&data_dir(), "app", &format!("Detour window {} started ({os}, webview {webview})", detour_core::VERSION));
            // The window is made here, not from the config: a vault folder of its own (a test vault,
            // a portable copy) runs beside the installed Detour, and two webviews sharing one data
            // folder but started differently fail to start (WebView2 0x8007139F).
            let config = app.config().app.windows.iter().find(|w| w.label == "main").cloned().expect("main window in tauri.conf.json");
            let mut window = tauri::WebviewWindowBuilder::from_config(app.handle(), &config)?;
            if std::env::var_os("DETOUR_DATA_DIR").is_some() {
                window = window.data_directory(data_dir().join("webview"));
            }
            // The UI leaves out what a sandbox can't do (updates, other programs), see `api.flatpak`.
            if flatpak_id().is_some() {
                window = window.initialization_script("window.__DETOUR_FLATPAK__ = true;");
            }
            webview::watch(&window.build()?);
            // No tray on this system (some Linux desktops): the window just closes, as before.
            let _ = tray(app.handle());
            // The window starts hidden; in the tray it stays so until it is wanted.
            if !tray_only {
                show_window(app.handle());
            }
            Ok(())
        })
        .on_window_event(|w, e| {
            let tauri::WindowEvent::CloseRequested { api, .. } = e else { return };
            match w.state::<OnClose>().0.load(Ordering::Relaxed) {
                QUIT => {
                    api.prevent_close();
                    quit_all(w.app_handle().clone(), "Window closed");
                }
                // Sessions or tunnels would end: the window asks, and quits with `app_quit`.
                ASK => {
                    api.prevent_close();
                    let _ = w.emit("close-requested", ());
                }
                _ if w.app_handle().tray_by_id(TRAY).is_some() && w.state::<Keep>().0.load(Ordering::Relaxed) => {
                    api.prevent_close();
                    let _ = w.hide();
                }
                _ => {}
            }
        })
        .build(tauri::generate_context!())
        .expect("error while running Detour")
        .run(|_, e| {
            if let tauri::RunEvent::Exit = e {
                detour_core::logfile::stop("closed");
            }
        });
}

#[cfg(test)]
mod tests {
    #[cfg(target_os = "linux")]
    #[test]
    fn only_a_package_the_system_knows_is_replaced_by_detour() {
        use super::{Packed, system_updates_it};
        use std::path::Path;
        let files = std::env::temp_dir().join(format!("detour-files-{}.list", std::process::id()));
        let exe = Path::new("/usr/bin/detour-desktop");
        let no_rpm = |_: &Path| false;
        // Arch: made from our .deb, and there is no dpkg.
        assert!(system_updates_it(Packed::Deb, exe, false, &files, no_rpm));
        std::fs::write(&files, "/.\n/usr\n/usr/bin\n/usr/bin/detour\n/usr/bin/detour-desktop\n").unwrap();
        assert!(!system_updates_it(Packed::Deb, exe, false, &files, no_rpm));
        assert!(system_updates_it(Packed::Deb, Path::new("/opt/detour/detour-desktop"), false, &files, no_rpm));
        assert!(system_updates_it(Packed::Rpm, exe, false, &files, no_rpm));
        assert!(!system_updates_it(Packed::Rpm, exe, false, &files, |_| true));
        // The AppImage's file, and one unpacked into a package.
        assert!(!system_updates_it(Packed::AppImage, exe, true, &files, no_rpm));
        assert!(system_updates_it(Packed::AppImage, exe, false, &files, no_rpm));
        assert!(system_updates_it(Packed::Other, exe, false, &files, no_rpm));
        std::fs::remove_file(&files).unwrap();
    }

    /// The UI sends a command to the window only if it is in api.ts's WINDOW_COMMANDS, and every
    /// other one to the core, which doesn't know the window's commands.
    #[test]
    fn the_ui_knows_every_window_command() {
        let lib = include_str!("lib.rs");
        let list = lib.split("generate_handler![").nth(1).and_then(|s| s.split(']').next()).expect("generate_handler!");
        let api = include_str!("../../src/lib/api.ts");
        let known = api.split("const WINDOW_COMMANDS = new Set([").nth(1).and_then(|s| s.split(']').next()).expect("WINDOW_COMMANDS in api.ts");
        for command in list.split(',').map(|c| c.trim().rsplit("::").next().unwrap_or_default()).filter(|c| !c.is_empty()) {
            if command != "core_call" && command != "core_stream" {
                assert!(known.contains(&format!("\"{command}\"")), "{command} is not in WINDOW_COMMANDS (src/lib/api.ts)");
            }
        }
    }
}
