//! Who may use the core without asking.
//!
//! Any program of this user can reach the socket, an agent with a shell included.
//! So the command line works only in a terminal the person trusted: by "Allow" in
//! the window, or by typing the master password there. The core finds the terminal
//! itself, from the process on the other end of the socket (its parent is the shell),
//! so a program can't claim to be another terminal. The window is trusted when it is
//! the app's own program. Agents get tokens instead (see `agents`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Serialize;
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

/// How long a terminal stays trusted (while its shell runs).
const GRANT: Duration = Duration::from_secs(12 * 3600);

/// The shell a client runs in, as the core sees it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Terminal {
    /// Its process id and start time: a reused id is another terminal.
    #[serde(skip)]
    pub key: String,
    /// The shell's program, to show when asking (`pwsh.exe`, `bash`).
    pub name: String,
    pub pid: u32,
    /// The program the shell runs in (`WindowsTerminal.exe`, `Code.exe`, an agent's), if known.
    pub host: Option<String>,
}

/// What the core knows of the program on the other end of a connection.
#[derive(Debug, Clone, Default)]
pub struct Peer {
    pub exe: Option<PathBuf>,
    pub terminal: Option<Terminal>,
}

pub fn peer(pid: Option<u32>) -> Peer {
    let Some(pid) = pid else { return Peer::default() };
    let Ok(mut sys) = System::new() else { return Peer::default() };
    let refresh = ProcessRefreshKind::nothing().with_exe(UpdateKind::Always);
    sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[Pid::from_u32(pid)]), true, refresh);
    let Some(me) = sys.process(Pid::from_u32(pid)) else { return Peer::default() };
    let (exe, parent) = (me.exe().map(Path::to_path_buf), me.parent());
    // The terminal is the shell the command runs in. Shells that start each command through
    // another copy of themselves (Git Bash, a subshell) count as one: the outermost of them.
    let mut proc = |pid: Pid| {
        sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), true, refresh);
        sys.process(pid).map(|p| (p.name().to_string_lossy().to_string(), p.parent(), p.start_time()))
    };
    let terminal = parent.and_then(|mut shell| {
        let (name, mut up, mut started) = {
            let (n, u, s) = proc(shell)?;
            (n, u, s)
        };
        let mut host = None;
        for _ in 0..16 {
            let Some(next) = up else { break };
            let Some((n, u, s)) = proc(next) else { break };
            if n != name {
                host = Some(n);
                break;
            }
            (shell, up, started) = (next, u, s);
        }
        Some(Terminal { key: format!("{}:{started}", shell.as_u32()), name, pid: shell.as_u32(), host })
    });
    Peer { exe, terminal }
}

fn canon(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

/// Whether two files hold the same bytes (a program and a copy of it), sizes first.
fn same_bytes(a: &Path, b: &Path) -> bool {
    use std::io::Read;
    let (Ok(fa), Ok(fb)) = (std::fs::File::open(a), std::fs::File::open(b)) else { return false };
    if fa.metadata().map(|m| m.len()).ok() != fb.metadata().map(|m| m.len()).ok() {
        return false;
    }
    let (mut ra, mut rb) = (std::io::BufReader::new(fa), std::io::BufReader::new(fb));
    let (mut ba, mut bb) = (vec![0u8; 1 << 16], vec![0u8; 1 << 16]);
    loop {
        let (Ok(na), Ok(nb)) = (read_full(&mut ra, &mut ba), read_full(&mut rb, &mut bb)) else { return false };
        if na != nb || ba[..na] != bb[..nb] {
            return false;
        }
        if na == 0 {
            return true;
        }
    }

    fn read_full(r: &mut impl Read, buf: &mut [u8]) -> std::io::Result<usize> {
        let mut n = 0;
        while n < buf.len() {
            match r.read(&mut buf[n..])? {
                0 => break,
                k => n += k,
            }
        }
        Ok(n)
    }
}

/// The window the core trusts without the master password. The program that starts the core
/// names it (`--app`), but any program can start a core: what it names counts only when it is
/// where Detour is installed, or this very program (the window runs its core from its own
/// program: on Windows from a copy, from an AppImage in another mount of it). A debug build
/// takes it as it is: a development build runs from its target folder.
pub fn window_program(named: Option<PathBuf>) -> Option<PathBuf> {
    window_program_for(named, cfg!(debug_assertions))
}

fn window_program_for(named: Option<PathBuf>, debug: bool) -> Option<PathBuf> {
    let named = named?;
    if debug {
        return Some(named);
    }
    let n = canon(&named);
    if detour_ipc::install_places().iter().any(|p| canon(p) == n) {
        return Some(named);
    }
    let me = std::env::current_exe().ok()?;
    (canon(&me) == n || same_bytes(&me, &named)).then_some(named)
}

/// Is `exe` the app's own program (the window): the trusted one (see `window_program`), or a
/// copy of it byte for byte (another mount of the same AppImage).
pub fn is_app(exe: &Path, app: Option<&Path>) -> bool {
    app.is_some_and(|a| canon(a) == canon(exe) || same_bytes(a, exe))
}

/// Terminals trusted until a moment.
#[derive(Default)]
pub struct Grants(Mutex<HashMap<String, Instant>>);

impl Grants {
    pub fn grant(&self, t: &Terminal) {
        self.0.lock().unwrap().insert(t.key.clone(), Instant::now() + GRANT);
    }

    pub fn holds(&self, t: &Terminal) -> bool {
        let mut g = self.0.lock().unwrap();
        g.retain(|_, until| *until > Instant::now());
        g.contains_key(&t.key)
    }

    /// Forgets every terminal (when the vault locks).
    pub fn clear(&self) {
        self.0.lock().unwrap().clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_is_one_where_detour_is_installed_or_this_very_program() {
        let me = std::env::current_exe().unwrap();
        let dir = std::env::temp_dir().join(format!("detour-window-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // A copy of this program (the core runs from one on Windows) is it.
        let copy = dir.join("copy");
        std::fs::copy(&me, &copy).unwrap();
        // Another program, whatever it is called, is not.
        let other = dir.join("detour-desktop");
        std::fs::write(&other, b"not detour").unwrap();
        assert_eq!(window_program_for(Some(me.clone()), false), Some(me.clone()));
        assert_eq!(window_program_for(Some(copy.clone()), false), Some(copy.clone()));
        assert_eq!(window_program_for(Some(other.clone()), false), None);
        assert_eq!(window_program_for(None, false), None);
        // A development build is told where its window is.
        assert_eq!(window_program_for(Some(other.clone()), true), Some(other.clone()));
        assert!(is_app(&copy, Some(&me)) && !is_app(&other, Some(&me)));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
