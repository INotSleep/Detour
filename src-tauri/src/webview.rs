//! When the webview's own processes fail (WebView2 on Windows): what failed goes into the log, and
//! the window comes back instead of staying white. A page that died is loaded again; when the
//! browser process itself died the window starts again (a few times, then it closes). The
//! window, once back, says what happened (`window_failure`).

use std::sync::Mutex;

use serde_json::Value;

/// What failed before this page loaded, for it to say once.
#[derive(Default)]
pub struct Failure(pub Mutex<Option<Value>>);

/// The failure that made the window start again, passed to the new process.
const FAILED: &str = "DETOUR_WINDOW_FAILED";
#[cfg_attr(not(windows), allow(dead_code))]
/// `count first-unix-time` of the restarts in a row.
const RESTARTS: &str = "DETOUR_WINDOW_RESTARTS";
#[cfg_attr(not(windows), allow(dead_code))]
/// Restarts that close together mean it fails each time: no more after these.
const MAX_RESTARTS: u32 = 2;
#[cfg_attr(not(windows), allow(dead_code))]
const RESTART_WINDOW_SECS: u64 = 300;

impl Failure {
    /// The failure a restarted window was started for, if it was.
    pub fn from_env() -> Self {
        let v = std::env::var(FAILED).ok().and_then(|s| serde_json::from_str(&s).ok());
        // SAFETY: at start, before other threads read the environment.
        unsafe { std::env::remove_var(FAILED) };
        Self(Mutex::new(v))
    }
}

/// What failed before this page loaded (once), for the window to say.
#[tauri::command]
pub fn window_failure(failure: tauri::State<'_, Failure>) -> Option<Value> {
    failure.0.lock().unwrap().take()
}

#[cfg_attr(not(windows), allow(dead_code))]
fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

#[cfg_attr(not(windows), allow(dead_code))]
/// Whether the window may start again after a failure, counting it if so.
fn may_restart() -> bool {
    let (count, first) = std::env::var(RESTARTS)
        .ok()
        .and_then(|s| {
            let mut it = s.split_whitespace();
            Some((it.next()?.parse::<u32>().ok()?, it.next()?.parse::<u64>().ok()?))
        })
        .filter(|&(_, first)| now().saturating_sub(first) < RESTART_WINDOW_SECS)
        .unwrap_or((0, now()));
    if count >= MAX_RESTARTS {
        return false;
    }
    // SAFETY: the process is about to be replaced; the new one inherits this.
    unsafe { std::env::set_var(RESTARTS, format!("{} {first}", count + 1)) };
    true
}

#[cfg(windows)]
pub fn watch<R: tauri::Runtime>(window: &tauri::WebviewWindow<R>) {
    use tauri::Manager;
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    use serde_json::json;
    use webview2_com::{ProcessFailedEventHandler, take_pwstr};
    use windows_core::{Interface, PWSTR};

    let app = window.app_handle().clone();
    let _ = window.with_webview(move |pv| unsafe {
        let Ok(webview) = pv.controller().CoreWebView2() else { return };
        let handler = ProcessFailedEventHandler::create(Box::new(move |sender, args| {
            let Some(args) = args else { return Ok(()) };
            let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
            args.ProcessFailedKind(&mut kind)?;
            let mut failed = json!({ "process": process_name(kind) });
            if let Ok(a) = args.cast::<ICoreWebView2ProcessFailedEventArgs2>() {
                let mut reason = COREWEBVIEW2_PROCESS_FAILED_REASON::default();
                if a.Reason(&mut reason).is_ok() {
                    failed["reason"] = json!(reason_name(reason));
                }
                let mut code = 0i32;
                if a.ExitCode(&mut code).is_ok() && code != 0 {
                    failed["exitCode"] = json!(format!("{:#010x}", code as u32));
                }
            }
            if let Ok(a) = args.cast::<ICoreWebView2ProcessFailedEventArgs3>() {
                let mut path = PWSTR::null();
                if a.FailureSourceModulePath(&mut path).is_ok() && !path.is_null() {
                    let path = take_pwstr(path);
                    if let Some(file) = path.rsplit('\\').next().filter(|f| !f.is_empty()) {
                        failed["module"] = json!(file);
                    }
                }
            }
            let line = describe(&failed);
            match kind {
                COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED | COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE => {
                    detour_core::logfile::error(&format!("{line}: the window loads again"));
                    *app.state::<Failure>().0.lock().unwrap() = Some(failed);
                    if let Some(w) = sender {
                        let _ = w.Reload();
                    }
                }
                COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED => {
                    if may_restart() {
                        detour_core::logfile::error(&format!("{line}: the window starts again"));
                        detour_core::logfile::stop("starting again after WebView2 failed");
                        // SAFETY: the process is about to be replaced; the new one reads it.
                        std::env::set_var(FAILED, failed.to_string());
                        app.restart();
                    } else {
                        // A dead window left open would take over the next start of Detour (one
                        // instance), and that one would be white too: this one goes instead.
                        detour_core::logfile::error(&format!("{line}: it failed again soon after starting, so the window closes"));
                        detour_core::logfile::stop("WebView2 kept failing");
                        app.exit(1);
                    }
                }
                // A frame, the GPU or a helper process: WebView2 starts it again itself.
                _ => detour_core::logfile::write("warn", &line),
            }
            Ok(())
        }));
        let mut token = 0i64;
        let _ = webview.add_ProcessFailed(&handler, &mut token);
    });

    fn process_name(k: COREWEBVIEW2_PROCESS_FAILED_KIND) -> &'static str {
        match k {
            COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED => "browser",
            COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED => "page",
            COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE => "page (not responding)",
            COREWEBVIEW2_PROCESS_FAILED_KIND_FRAME_RENDER_PROCESS_EXITED => "frame",
            COREWEBVIEW2_PROCESS_FAILED_KIND_UTILITY_PROCESS_EXITED => "utility",
            COREWEBVIEW2_PROCESS_FAILED_KIND_SANDBOX_HELPER_PROCESS_EXITED => "sandbox helper",
            COREWEBVIEW2_PROCESS_FAILED_KIND_GPU_PROCESS_EXITED => "GPU",
            _ => "other",
        }
    }

    fn reason_name(r: COREWEBVIEW2_PROCESS_FAILED_REASON) -> &'static str {
        match r {
            COREWEBVIEW2_PROCESS_FAILED_REASON_UNRESPONSIVE => "stopped responding",
            COREWEBVIEW2_PROCESS_FAILED_REASON_TERMINATED => "was terminated",
            COREWEBVIEW2_PROCESS_FAILED_REASON_CRASHED => "crashed",
            COREWEBVIEW2_PROCESS_FAILED_REASON_LAUNCH_FAILED => "failed to start",
            COREWEBVIEW2_PROCESS_FAILED_REASON_OUT_OF_MEMORY => "ran out of memory",
            COREWEBVIEW2_PROCESS_FAILED_REASON_PROFILE_DELETED => "lost its profile",
            _ => "ended unexpectedly",
        }
    }
}

#[cfg(not(windows))]
pub fn watch<R: tauri::Runtime>(_window: &tauri::WebviewWindow<R>) {}

#[cfg_attr(not(windows), allow(dead_code))]
/// `WebView2 browser process crashed (exit code 0xc0000005) in RTSSHooks64.dll`
fn describe(f: &Value) -> String {
    let mut s = format!("WebView2 {} process", f["process"].as_str().unwrap_or("other"));
    if let Some(r) = f["reason"].as_str() {
        s += &format!(" {r}");
    } else {
        s += " ended";
    }
    if let Some(c) = f["exitCode"].as_str() {
        s += &format!(" (exit code {c})");
    }
    if let Some(m) = f["module"].as_str() {
        s += &format!(" in {m}");
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_failure_reads_as_one_line() {
        let f = json!({ "process": "browser", "reason": "crashed", "exitCode": "0xc0000005", "module": "RTSSHooks64.dll" });
        assert_eq!(describe(&f), "WebView2 browser process crashed (exit code 0xc0000005) in RTSSHooks64.dll");
        assert_eq!(describe(&json!({ "process": "GPU" })), "WebView2 GPU process ended");
    }
}
