//! Linux: a window that starts while the desktop's accessibility bus can't be used.
//!
//! GTK's bridge to that bus (atk-bridge) hooks into the webview before it connects, and leaves
//! the hooks behind when connecting fails; WebKitGTK then calls them as soon as the page loads,
//! and the window dies with a segfault. So the same connection is tried first, and without it
//! the bridge is told not to start. With a working bus nothing changes: the bridge goes on with
//! this connection.

use std::ffi::c_void;

const NO_BRIDGE: &str = "NO_AT_BRIDGE";

/// Call before GTK starts and before other threads read the environment.
pub fn prepare() {
    if std::env::var_os(NO_BRIDGE).is_some() || bus_answers() != Some(false) {
        return;
    }
    detour_core::logfile::write("warn", "the accessibility bus can't be used: the window starts without screen reader support");
    // SAFETY: at start, before other threads read the environment.
    unsafe { std::env::set_var(NO_BRIDGE, "1") };
}

/// Asks the bridge's own library (libatspi) for its connection. `None`: there is no library, so
/// no bridge either.
fn bus_answers() -> Option<bool> {
    // SAFETY: the library stays loaded; the function takes nothing and returns a pointer it owns.
    unsafe {
        let lib = libc::dlopen(c"libatspi.so.0".as_ptr(), libc::RTLD_NOW | libc::RTLD_GLOBAL);
        if lib.is_null() {
            return None;
        }
        let f = libc::dlsym(lib, c"atspi_get_a11y_bus".as_ptr());
        if f.is_null() {
            return None;
        }
        let get: unsafe extern "C" fn() -> *mut c_void = std::mem::transmute(f);
        Some(!get().is_null())
    }
}
