//! Detour started by its MCP bundle (`detour-<version>.mcpb`, Claude Desktop): the bundle's
//! manifest and launcher (`packaging/mcpb`) say so in the environment. What the agent should
//! pass on to the person about it:
//! - the bundle runs its own `detour` (no Detour installed) and a newer Detour is out: nothing
//!   updates that copy, so the extension needs updating, or Detour installing;
//! - the bundle's launcher is older than this Detour can be started by.

use std::path::Path;

use serde_json::{Value, json};

/// The bundle that started this `detour`, from what its manifest and launcher set.
pub struct Bundle {
    /// The bundle's version (`DETOUR_MCPB_VERSION`).
    pub version: String,
    /// Its launcher's version (`DETOUR_MCPB_LAUNCHER`), 0 when it doesn't say.
    pub launcher: u32,
    /// The launcher found no Detour installed and runs the bundle's own `detour`.
    pub own: bool,
    /// The person lets it look for updates (the extension's setting).
    pub check: bool,
}

impl Bundle {
    pub fn from_env() -> Option<Self> {
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        Some(Self {
            version: var("DETOUR_MCPB_VERSION")?,
            launcher: var("DETOUR_MCPB_LAUNCHER").and_then(|v| v.parse().ok()).unwrap_or(0),
            own: var("DETOUR_MCPB_OWN").is_some_and(|v| v == "1"),
            check: var("DETOUR_CHECK_UPDATES").is_none_or(|v| v != "false"),
        })
    }

    /// What the core is told in `hello`, for the window to show.
    pub fn hello(&self) -> Value {
        json!({ "version": self.version, "launcher": self.launcher })
    }

    fn stale(&self) -> bool {
        self.launcher < detour_core::mcp_clients::MCPB_LAUNCHER
    }

    /// Whether to ask GitHub for the latest Detour: only for the bundle's own copy, when allowed.
    pub fn checks(&self) -> bool {
        self.own && self.check
    }

    /// What the agent should tell the person, if anything. `latest`: the newest Detour known.
    pub fn notice(&self, latest: Option<&str>) -> Option<String> {
        let get = "https://github.com/INotSleep/Detour/releases/latest";
        if self.stale() {
            return Some(format!(
                "Tell the person: the Detour extension in this AI client ({}) is older than the Detour installed on this computer and may stop working. They should install the extension again from {get} (the .mcpb file).",
                self.version
            ));
        }
        let latest = latest.filter(|l| self.own && detour_core::github::newer(l, detour_core::VERSION))?;
        Some(format!(
            "Tell the person: Detour {latest} is out, while this Detour extension runs its own Detour {}, which nothing updates. They can install the extension again from {get} (the .mcpb file), or install Detour from https://detourssh.com: the extension then uses it and it keeps itself up to date.",
            detour_core::VERSION
        ))
    }
}

/// How often GitHub is asked.
const DAY: u64 = 24 * 60 * 60;

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// The newest Detour last heard of (`mcp-update.json` in the data folder), and whether it is a day old.
pub fn cached(dir: &Path) -> (Option<String>, bool) {
    let v: Value = std::fs::read(dir.join("mcp-update.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let latest = v["latest"].as_str().map(str::to_string);
    let due = now().saturating_sub(v["checked"].as_u64().unwrap_or(0)) >= DAY;
    (latest, due)
}

/// Asks GitHub for the newest Detour and keeps the answer. A failure is kept as a check too,
/// so an offline computer isn't asked again before the day is out.
pub fn refresh(dir: &Path) -> Option<String> {
    let (before, _) = cached(dir);
    let latest = detour_core::github::latest_release().ok().or(before);
    let _ = std::fs::create_dir_all(dir);
    let _ = std::fs::write(dir.join("mcp-update.json"), json!({ "checked": now(), "latest": latest }).to_string());
    latest
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bundle(launcher: u32, own: bool) -> Bundle {
        Bundle { version: "0.6.0".into(), launcher, own, check: true }
    }

    #[test]
    fn what_the_agent_is_told() {
        let current = detour_core::mcp_clients::MCPB_LAUNCHER;
        // The bundle's own copy, a newer Detour out.
        let n = bundle(current, true).notice(Some("999.0.0")).unwrap();
        assert!(n.contains("Detour 999.0.0 is out") && n.contains("detourssh.com"), "{n}");
        // Nothing newer, or the installed Detour runs (it updates itself): nothing to say.
        assert!(bundle(current, true).notice(Some(detour_core::VERSION)).is_none());
        assert!(bundle(current, false).notice(Some("999.0.0")).is_none());
        assert!(bundle(current, true).notice(None).is_none());
        // A launcher older than this Detour fits.
        let n = bundle(current - 1, false).notice(None).unwrap();
        assert!(n.contains("older than the Detour installed"), "{n}");
    }

    #[test]
    fn the_answer_is_kept_for_a_day() {
        let dir = std::env::temp_dir().join(format!("detour-bundle-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(cached(&dir), (None, true));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("mcp-update.json"), json!({ "checked": now(), "latest": "0.7.0" }).to_string()).unwrap();
        assert_eq!(cached(&dir), (Some("0.7.0".into()), false));
        std::fs::write(dir.join("mcp-update.json"), json!({ "checked": now() - DAY, "latest": "0.7.0" }).to_string()).unwrap();
        assert_eq!(cached(&dir), (Some("0.7.0".into()), true));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
