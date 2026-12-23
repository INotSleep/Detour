//! Which operating system a host runs, for the mark its row shows. The version its SSH server
//! gives often says it (Debian's and Ubuntu's do); otherwise one read-only command, once per
//! server version, over the connection a person's session already has.

use std::sync::{Arc, Weak};
use std::time::Duration;

use russh::{ChannelMsg, client};
use serde::{Deserialize, Serialize};

use crate::ssh::Client;

/// Linux distributions told apart, by `ID` in their `/etc/os-release`; others are `linux`.
const DISTROS: &[&str] = &[
    "almalinux", "alpine", "amzn", "arch", "centos", "debian", "fedora", "gentoo", "kali", "linuxmint", "manjaro", "nixos", "ol", "openwrt", "raspbian", "rhel", "rocky", "sles", "suse", "ubuntu",
];

/// Any shell takes it: what isn't there only makes an error on stderr.
const ASK: &str = "uname -s; cat /etc/os-release";
const ASK_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_ANSWER: usize = 8 * 1024;

/// What this device knows of a host's system.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostOs {
    /// One of the names this module gives, or none: the server was asked and it didn't say.
    pub os: Option<String>,
    /// The version its SSH server gave: another one, and the system is looked at again.
    pub server: String,
    /// Where the host pointed then.
    pub endpoint: String,
}

/// The system a server's version names (`SSH-2.0-OpenSSH_9.6p1 Ubuntu-3ubuntu13`).
pub fn from_version(server: &str) -> Option<&'static str> {
    let s = server.to_ascii_lowercase();
    let has = |what: &str| s.contains(what);
    Some(match () {
        _ if has("openssh_for_windows") => "windows",
        _ if has("raspbian") || has("+rpt") => "raspbian",
        _ if has("ubuntu") => "ubuntu",
        _ if has("debian") => "debian",
        _ if has("freebsd") => "freebsd",
        _ if has("netbsd") => "netbsd",
        _ => return None,
    })
}

/// Only servers that run on a system with a shell are asked: a switch or a router may take a
/// second channel badly.
fn can_be_asked(server: &str) -> bool {
    let s = server.to_ascii_lowercase();
    s.contains("openssh") || s.contains("dropbear")
}

/// The system in the answer to [`ASK`].
fn from_answer(answer: &str) -> Option<&'static str> {
    let kernel = answer.lines().map(str::trim).find(|l| !l.is_empty())?;
    match kernel {
        "Darwin" => return Some("macos"),
        "FreeBSD" => return Some("freebsd"),
        "NetBSD" => return Some("netbsd"),
        "OpenBSD" => return Some("openbsd"),
        "Linux" => {}
        _ => return None,
    }
    let id = answer.lines().find_map(|l| l.trim().strip_prefix("ID=")).map(|v| v.trim_matches(['"', '\'']).to_ascii_lowercase()).unwrap_or_default();
    // openSUSE names each of its editions (`opensuse-leap`).
    let id = if id.starts_with("opensuse") { "suse" } else { id.as_str() };
    Some(DISTROS.iter().find(|d| **d == id).copied().unwrap_or("linux"))
}

/// Looks at the system of a server just logged in to, without keeping its connection open.
pub struct Probe {
    pub(crate) handle: Weak<client::Handle<Client>>,
    /// The version the server gave.
    pub server: String,
    pub endpoint: String,
}

impl Probe {
    /// `None` when the connection ended before the server answered.
    pub async fn look(self) -> Option<HostOs> {
        let os = match from_version(&self.server) {
            None if can_be_asked(&self.server) => {
                let handle = self.handle.upgrade()?;
                let answer = tokio::time::timeout(ASK_TIMEOUT, ask(&handle)).await.ok().flatten();
                if answer.is_none() && handle.is_closed() {
                    return None;
                }
                answer.and_then(|a| from_answer(&a))
            }
            named => named,
        };
        Some(HostOs { os: os.map(Into::into), server: self.server, endpoint: self.endpoint })
    }
}

async fn ask(handle: &Arc<client::Handle<Client>>) -> Option<String> {
    let mut channel = handle.channel_open_session().await.ok()?;
    channel.exec(true, ASK).await.ok()?;
    let _ = channel.eof().await;
    let mut out = Vec::new();
    while let Some(msg) = channel.wait().await {
        match msg {
            ChannelMsg::Data { data } => {
                out.extend_from_slice(&data);
                if out.len() > MAX_ANSWER {
                    break;
                }
            }
            ChannelMsg::Failure | ChannelMsg::Close => break,
            _ => {}
        }
    }
    let _ = channel.close().await;
    Some(String::from_utf8_lossy(&out).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_servers_version_names_its_system() {
        for (server, os) in [
            ("SSH-2.0-OpenSSH_9.6p1 Ubuntu-3ubuntu13.5", Some("ubuntu")),
            ("SSH-2.0-OpenSSH_10.0p2 Debian-7", Some("debian")),
            ("SSH-2.0-OpenSSH_9.2p1 Debian-2+deb12u3+rpt1", Some("raspbian")),
            ("SSH-2.0-OpenSSH_9.7 FreeBSD-20240701", Some("freebsd")),
            ("SSH-2.0-OpenSSH_for_Windows_9.5", Some("windows")),
            ("SSH-2.0-OpenSSH_9.9", None),
            ("SSH-2.0-Cisco-1.25", None),
        ] {
            assert_eq!(from_version(server), os, "{server}");
        }
        assert!(can_be_asked("SSH-2.0-OpenSSH_9.9") && can_be_asked("SSH-2.0-dropbear"));
        assert!(!can_be_asked("SSH-2.0-Cisco-1.25") && !can_be_asked("SSH-2.0-ROSSSH"));
    }

    #[test]
    fn the_answer_names_a_known_system_only() {
        assert_eq!(from_answer("Darwin\n"), Some("macos"));
        assert_eq!(from_answer("Linux\nNAME=\"Rocky Linux\"\nID=\"rocky\"\nID_LIKE=\"rhel centos fedora\"\n"), Some("rocky"));
        assert_eq!(from_answer("Linux\nVERSION_ID=\"15.6\"\nID=\"opensuse-leap\"\n"), Some("suse"));
        assert_eq!(from_answer("Linux\r\nID=nixos\r\n"), Some("nixos"));
        // Its family isn't what it is.
        assert_eq!(from_answer("Linux\nID=pop\nID_LIKE=\"ubuntu debian\"\n"), Some("linux"));
        assert_eq!(from_answer("Linux\nID=<b>x</b>\n"), Some("linux"));
        assert_eq!(from_answer("Linux\n"), Some("linux"));
        assert_eq!(from_answer("This account is for git only.\nLinux\nID=debian\n"), None);
        assert_eq!(from_answer(""), None);
    }
}
