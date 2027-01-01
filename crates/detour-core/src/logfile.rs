//! The log: what went wrong in the core, the window and the command line, so a problem can be
//! traced afterwards. One file in the data folder (`logs/detour.log`); when it grows past a limit
//! it becomes `detour.1.log` and a new one starts.
//!
//! The programs that run for long (the core, the window) say when they start and stop, and the
//! next start says when the last run ended without stopping (it crashed or was killed). What
//! crashed them goes in too: a panic with its backtrace, on Windows the exception and the module it
//! happened in, and what they print to stderr when no terminal shows it.
//!
//! Never what is typed into terminals, never a secret (calls are logged by their method and
//! error, not their arguments).

use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, Once};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// How big the file grows before it is set aside.
const MAX: u64 = 2 * 1024 * 1024;
/// How often a running program marks that it still runs.
const BEAT: Duration = Duration::from_secs(60);

struct Log {
    path: PathBuf,
    /// Which program writes: core, app, cli.
    who: &'static str,
}

static LOG: Mutex<Option<Log>> = Mutex::new(None);
static PANICS: Once = Once::new();
/// Whether stderr goes into the log: a panic is then written once, not twice.
static STDERR: AtomicBool = AtomicBool::new(false);
/// This run's mark (`logs/<who>.run`) while it runs: its start, and when it was last seen running.
static RUN: Mutex<Option<PathBuf>> = Mutex::new(None);

pub fn dir(data_dir: &Path) -> PathBuf {
    data_dir.join("logs")
}

pub fn path(data_dir: &Path) -> PathBuf {
    dir(data_dir).join("detour.log")
}

/// Logs this process's errors as `who`, and what makes it crash (with a backtrace).
pub fn init(data_dir: &Path, who: &'static str) {
    // The data folder holds the vault and the identity: no other user may even list it.
    let _ = crate::localfs::private_dir(data_dir);
    *LOG.lock().unwrap_or_else(|e| e.into_inner()) = Some(Log { path: path(data_dir), who });
    PANICS.call_once(|| {
        let before = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            write("panic", &format!("{info}\n{}", std::backtrace::Backtrace::force_capture()));
            if !STDERR.load(Ordering::Relaxed) {
                before(info);
            }
        }));
    });
}

/// What crashes this process goes into the log: on Windows the exception and the module it
/// happened in, and with `stderr` what it prints there when no terminal shows it (a stack
/// overflow, an abort). For the core's and the window's own processes, not for one that runs
/// the core among other things (tests); stderr not for the window, where WebView2 writes its own.
pub fn catch_crashes(data_dir: &Path, stderr: bool) {
    if stderr && !std::io::stderr().is_terminal() {
        capture_stderr(&path(data_dir));
    }
    #[cfg(windows)]
    crash::catch();
}

/// The start of a program that runs until it is stopped (the core, the window): `line` goes in,
/// and before it how its last run ended if that one never stopped. [`stop`] at its end.
pub fn start(data_dir: &Path, who: &'static str, line: &str) {
    init(data_dir, who);
    let mark = dir(data_dir).join(format!("{who}.run"));
    if let Some(last) = Mark::read(&mark)
        && last.unclean(crate::VERSION, boot_time(), shutdown_time())
    {
        error(&last.describe(who));
    }
    info(line);
    let _ = std::fs::create_dir_all(dir(data_dir));
    let text = format!("{} {} {}", std::process::id(), crate::VERSION, now());
    if std::fs::write(&mark, text).is_ok() {
        *RUN.lock().unwrap_or_else(|e| e.into_inner()) = Some(mark);
        std::thread::spawn(|| {
            loop {
                std::thread::sleep(BEAT);
                let run = RUN.lock().unwrap_or_else(|e| e.into_inner());
                let Some(mark) = run.as_ref() else { break };
                if let Ok(f) = std::fs::File::options().write(true).open(mark) {
                    let _ = f.set_modified(SystemTime::now());
                }
            }
        });
    }
}

/// The end of a program [`start`]ed: why it stops goes in, and its mark goes. Only the first call counts.
pub fn stop(reason: &str) {
    let Some(mark) = RUN.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
    info(&format!("stopped: {reason}"));
    let _ = std::fs::remove_file(mark);
}

/// Adds a line (more lines are indented under it). Never fails: a log that can't be written is skipped.
pub fn write(level: &str, message: &str) {
    let guard = LOG.lock().unwrap_or_else(|e| e.into_inner());
    let Some(log) = guard.as_ref() else { return };
    let _ = append(log, level, message);
}

pub fn error(message: &str) {
    write("error", message);
}

pub fn info(message: &str) {
    write("info", message);
}

fn append(log: &Log, level: &str, message: &str) -> std::io::Result<()> {
    if let Some(dir) = log.path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    if std::fs::metadata(&log.path).is_ok_and(|m| m.len() > MAX) {
        let _ = std::fs::rename(&log.path, log.path.with_file_name("detour.1.log"));
        // stderr still points at the file set aside.
        if STDERR.load(Ordering::Relaxed) {
            capture_stderr(&log.path);
        }
    }
    let body = message.trim_end().replace('\n', "\n    ");
    let line = format!("{} {level:<5} {}[{}] {body}\n", timestamp(now()), log.who, std::process::id());
    std::fs::OpenOptions::new().create(true).append(true).open(&log.path)?.write_all(line.as_bytes())
}

/// Sends what this process prints to stderr (a stack overflow, an abort, what a library says
/// before it dies) to the end of the log.
fn capture_stderr(path: &Path) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let Ok(file) = std::fs::OpenOptions::new().create(true).append(true).open(path) else { return };
    #[cfg(windows)]
    {
        use std::os::windows::io::IntoRawHandle;
        use windows_sys::Win32::System::Console::{STD_ERROR_HANDLE, SetStdHandle};
        // The handle stays open for good: stderr is it now.
        let ok = unsafe { SetStdHandle(STD_ERROR_HANDLE, file.into_raw_handle() as _) } != 0;
        STDERR.store(ok, Ordering::Relaxed);
    }
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        let ok = unsafe { libc::dup2(file.as_raw_fd(), 2) } >= 0;
        STDERR.store(ok, Ordering::Relaxed);
    }
}

/// A run's mark as its file has it: `pid version started`, and the file's time is when it was last seen running.
#[derive(Debug, PartialEq)]
struct Mark {
    pid: u32,
    version: String,
    started: u64,
    seen: u64,
}

impl Mark {
    fn read(path: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(path).ok()?;
        let seen = std::fs::metadata(path).ok()?.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_secs();
        Self::parse(&text, seen)
    }

    fn parse(text: &str, seen: u64) -> Option<Self> {
        let mut it = text.split_whitespace();
        Some(Self { pid: it.next()?.parse().ok()?, version: it.next()?.to_string(), started: it.next()?.parse().ok()?, seen })
    }

    /// Whether the run ended without stopping, and not because an update replaced it or the computer went off.
    fn unclean(&self, version: &str, boot: Option<u64>, shutdown: Option<u64>) -> bool {
        if self.version != version {
            return false;
        }
        // Started again after it was last seen.
        if boot.is_some_and(|b| b > self.seen) {
            return false;
        }
        // Windows went off (also with fast startup, which keeps the boot) while it ran.
        let beat = BEAT.as_secs();
        !shutdown.is_some_and(|s| s + 5 >= self.seen && s <= self.seen + beat + 30)
    }

    fn describe(&self, who: &str) -> String {
        let what = if who == "app" { "window" } else { who };
        format!(
            "the last {what} (pid {}, started {}) ended without stopping: it crashed or was killed. Last seen running at {}",
            self.pid,
            timestamp(self.started),
            timestamp(self.seen)
        )
    }
}

/// When this computer started, in Unix seconds.
fn boot_time() -> Option<u64> {
    #[cfg(windows)]
    {
        let up = unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() } / 1000;
        return Some(now().saturating_sub(up));
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        let stat = std::fs::read_to_string("/proc/stat").ok()?;
        return stat.lines().find_map(|l| l.strip_prefix("btime ")).and_then(|s| s.trim().parse().ok());
    }
    #[cfg(target_os = "macos")]
    {
        // `{ sec = 1764000000, usec = 0 } Mon Nov 24 ...`
        let out = std::process::Command::new("sysctl").args(["-n", "kern.boottime"]).output().ok()?;
        let text = String::from_utf8_lossy(&out.stdout);
        return text.split("sec = ").nth(1)?.split(',').next()?.trim().parse().ok();
    }
    #[allow(unreachable_code)]
    None
}

/// When Windows last shut down, in Unix seconds.
fn shutdown_time() -> Option<u64> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_BINARY, RegGetValueW};
        let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
        let (key, value) = (wide(r"SYSTEM\CurrentControlSet\Control\Windows"), wide("ShutdownTime"));
        let mut filetime = 0u64;
        let mut size = 8u32;
        let rc = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), value.as_ptr(), RRF_RT_REG_BINARY, std::ptr::null_mut(), &mut filetime as *mut u64 as _, &mut size) };
        // 100 ns steps since 1601.
        return (rc == 0 && size == 8).then(|| (filetime / 10_000_000).saturating_sub(11_644_473_600));
    }
    #[allow(unreachable_code)]
    None
}

/// What crashes the process on Windows: the exception and where it happened.
#[cfg(windows)]
mod crash {
    use std::sync::OnceLock;
    use windows_sys::Win32::System::Diagnostics::Debug::{EXCEPTION_POINTERS, LPTOP_LEVEL_EXCEPTION_FILTER, SetUnhandledExceptionFilter};
    use windows_sys::Win32::System::LibraryLoader::{GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleFileNameW, GetModuleHandleExW};

    /// The filter there was before, which still runs after this one.
    static BEFORE: OnceLock<usize> = OnceLock::new();

    pub fn catch() {
        BEFORE.get_or_init(|| unsafe { SetUnhandledExceptionFilter(Some(filter)) }.map_or(0, |f| f as usize));
    }

    unsafe extern "system" fn filter(info: *const EXCEPTION_POINTERS) -> i32 {
        unsafe {
            if let Some(rec) = info.as_ref().and_then(|i| i.ExceptionRecord.as_ref()) {
                let code = rec.ExceptionCode as u32;
                let line = format!("{} ({code:#010x}) at {}", name(code), module_at(rec.ExceptionAddress as usize));
                // The process is broken: a lock held by the thread that crashed is not waited for.
                if let Ok(guard) = super::LOG.try_lock()
                    && let Some(log) = guard.as_ref()
                {
                    let _ = super::append(log, "crash", &line);
                }
                // Said here: the next start needn't say it ended without stopping.
                if let Ok(mut run) = super::RUN.try_lock()
                    && let Some(mark) = run.take()
                {
                    let _ = std::fs::remove_file(mark);
                }
            }
            match BEFORE.get().copied().filter(|&f| f != 0) {
                Some(f) => {
                    let before: LPTOP_LEVEL_EXCEPTION_FILTER = std::mem::transmute(f);
                    before.map_or(0, |f| f(info))
                }
                None => 0, // EXCEPTION_CONTINUE_SEARCH: Windows ends the process as it would.
            }
        }
    }

    fn name(code: u32) -> &'static str {
        match code {
            0xC000_0005 => "access violation",
            0xC000_00FD => "stack overflow",
            0xC000_0374 => "heap corruption",
            0xC000_0409 => "stack buffer overrun",
            0xC000_001D => "illegal instruction",
            0xC000_0094 => "integer division by zero",
            0xC000_0006 => "in-page error",
            0x8000_0003 => "breakpoint",
            _ => "exception",
        }
    }

    /// `name.dll+0x1234` for an address in a module.
    fn module_at(at: usize) -> String {
        unsafe {
            let mut module = std::ptr::null_mut();
            let flags = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
            if GetModuleHandleExW(flags, at as *const u16, &mut module) == 0 {
                return format!("{at:#x}");
            }
            let mut buf = [0u16; 512];
            let n = GetModuleFileNameW(module, buf.as_mut_ptr(), buf.len() as u32) as usize;
            let path = String::from_utf16_lossy(&buf[..n]);
            let file = path.rsplit('\\').next().unwrap_or(&path);
            format!("{file}+{:#x}", at - module as usize)
        }
    }
}

/// The end of the log (up to `max` bytes, from a line's start), for the window to show or copy.
pub fn tail(data_dir: &Path, max: usize) -> String {
    let text = std::fs::read(path(data_dir)).unwrap_or_default();
    let from = text.len().saturating_sub(max);
    let text = String::from_utf8_lossy(&text[from..]).to_string();
    match (from, text.find('\n')) {
        (0, _) | (_, None) => text,
        (_, Some(i)) => text[i + 1..].to_string(),
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// UTC, as `2026-11-14 12:03:04Z`.
fn timestamp(secs: u64) -> String {
    let secs = secs as i64;
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Days since 1970-01-01 to a civil date (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_go_in_and_the_end_comes_back() {
        let dir = std::env::temp_dir().join(format!("detour-log-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        init(&dir, "test");
        error("it broke\nat line 2");
        info("started");
        // The log is the whole process's: tests that run beside this one may write to it too.
        let text = tail(&dir, 1 << 20);
        let lines: Vec<&str> = text.lines().filter(|l| l.ends_with("] it broke") || *l == "    at line 2" || l.ends_with("] started")).collect();
        assert_eq!(lines.len(), 3, "{text}");
        assert!(lines[0].contains(" error test[") && lines[0].ends_with("it broke"), "{text}");
        assert_eq!(lines[1], "    at line 2");
        assert!(lines[2].ends_with("] started"));
        assert_eq!(&lines[0][4..5], "-");
        // From the middle of a line, the tail starts at the next one.
        let own = dir.join("own");
        std::fs::create_dir_all(path(&own).parent().unwrap()).unwrap();
        std::fs::write(path(&own), "one\ntwo\nthree\n").unwrap();
        assert_eq!(tail(&own, 12), "two\nthree\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn timestamps_are_utc_dates() {
        let t = timestamp(now());
        assert_eq!((t.len(), &t[10..11], &t[19..]), (20, " ", "Z"), "{t}");
        assert!(t.starts_with("20"));
        assert_eq!(timestamp(1_764_445_563), "2025-11-29 19:46:03Z");
    }

    #[test]
    fn a_run_that_never_stopped_is_told_from_an_update_and_a_shutdown() {
        let m = Mark::parse("4976 0.6.0 1764000000\n", 1764003600).unwrap();
        assert_eq!(m, Mark { pid: 4976, version: "0.6.0".into(), started: 1764000000, seen: 1764003600 });
        assert!(Mark::parse("garbage", 0).is_none());
        // The same version, the computer up all along, no shutdown since: it crashed or was killed.
        assert!(m.unclean("0.6.0", Some(1763990000), Some(1763980000)));
        assert!(m.unclean("0.6.0", None, None));
        // An update replaced it.
        assert!(!m.unclean("0.6.1", Some(1763990000), None));
        // The computer started again after it was last seen.
        assert!(!m.unclean("0.6.0", Some(1764003700), None));
        // Windows shut down within a beat of it last being seen (fast startup keeps the boot time).
        assert!(!m.unclean("0.6.0", Some(1763990000), Some(1764003640)));
        // A shutdown long after it was last seen: it had died before.
        assert!(m.unclean("0.6.0", Some(1763990000), Some(1764010000)));
        assert!(m.describe("app").starts_with("the last window (pid 4976, started 2025-11-24 16:00:00Z)"));
    }

    /// A process that crashes on an access violation leaves the exception and its module in the
    /// log, and its next start doesn't say it ended without stopping.
    #[cfg(windows)]
    #[test]
    fn a_crash_on_windows_goes_into_the_log() {
        if let Some(dir) = std::env::var_os("DETOUR_LOG_CRASH_DIR") {
            let dir = PathBuf::from(dir);
            catch_crashes(&dir, true);
            start(&dir, "core", "started to crash");
            unsafe { std::ptr::write_volatile(std::ptr::null_mut::<u32>(), 1) };
            return;
        }
        let dir = std::env::temp_dir().join(format!("detour-crash-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["logfile::tests::a_crash_on_windows_goes_into_the_log", "--exact", "--nocapture"])
            .env("DETOUR_LOG_CRASH_DIR", &dir)
            .output()
            .unwrap();
        assert!(!out.status.success());
        let text = tail(&dir, 1 << 20);
        assert!(text.contains("] started to crash"), "{text}");
        assert!(text.contains(" crash core[") && text.contains("access violation (0xc0000005) at detour_core-"), "{text}");
        assert!(!dir.join("logs").join("core.run").exists(), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn boot_time_is_in_the_past() {
        if let Some(b) = boot_time() {
            assert!(b > 1_500_000_000 && b <= now(), "{b}");
        }
        #[cfg(windows)]
        {
            let s = shutdown_time().expect("Windows keeps its last shutdown");
            assert!(s > 1_500_000_000 && s <= now(), "{s}");
        }
    }
}
