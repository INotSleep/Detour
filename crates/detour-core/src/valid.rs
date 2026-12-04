//! What a host's and a proxy's fields may hold. They end up in `ssh` commands and
//! `~/.ssh/config` entries (see `export`), and a team's are written by other people,
//! so the same rules hold wherever they come from: the UI, a Detour file, a team's log.

use crate::model::{HostView, Proxy, ProxyKind, ProxyView};
use crate::{Error, Result};

/// Characters that change how the text around them shows, or what a line is, without being
/// seen: controls (C0, DEL, C1), Unicode format characters (category Cf, the bidi marks
/// among them) and the line and paragraph separators.
pub fn is_hidden(c: char) -> bool {
    c.is_control()
        || matches!(c as u32,
            0x00AD | 0x0600..=0x0605 | 0x061C | 0x06DD | 0x070F | 0x0890..=0x0891 | 0x08E2 | 0x180E
            | 0x200B..=0x200F | 0x2028..=0x202E | 0x2060..=0x2064 | 0x2066..=0x206F | 0xFEFF | 0xFFF9..=0xFFFB
            | 0x110BD | 0x110CD | 0x13430..=0x1343F | 0x1BCA0..=0x1BCA3 | 0x1D173..=0x1D17A | 0xE0001 | 0xE0020..=0xE007F)
}

/// `s` without hidden characters (see [`is_hidden`]).
pub fn without_hidden(s: &str) -> String {
    s.chars().filter(|c| !is_hidden(*c)).collect()
}

/// A name people read: a host's label or group, a proxy's name. Anything but hidden characters.
pub fn name(s: &str) -> bool {
    !s.chars().any(is_hidden)
}

/// A host name or an IP address: letters, digits, `.`, `-`, `_`, `:` and `[]` (IPv6) and
/// `%` (an IPv6 zone), not starting with `-`. Empty is "not set".
pub fn address(s: &str) -> bool {
    !s.starts_with('-') && s.chars().all(|c| c.is_alphanumeric() || "._-:[]%".contains(c))
}

/// Characters a shell or an ssh config reads as more than a letter.
const SPECIAL: &str = "\"'`$;&|<>(){}[]*?!#%=,";

/// A user name: no spaces, hidden characters or characters a shell or ssh reads specially,
/// not starting with `-`. `@` and `\` stay (`name@domain`, `DOMAIN\name`).
pub fn user(s: &str) -> bool {
    !s.starts_with('-') && !s.chars().any(|c| c.is_whitespace() || is_hidden(c) || SPECIAL.contains(c))
}

fn field(ok: bool, name: &str) -> Result<()> {
    if ok { Ok(()) } else { Err(Error::InvalidField { field: name.into() }) }
}

/// The fields of a host, as they are in a host of any vault (personal or a team's).
pub fn host_fields(group: &str, label: &str, address: &str, user: &str, proxy: Option<&Proxy>) -> Result<()> {
    field(self::name(group), "group")?;
    field(self::name(label), "label")?;
    field(self::address(address), "address")?;
    field(self::user(user), "user")?;
    match proxy {
        Some(Proxy::Socks5 { address, user, .. } | Proxy::Http { address, user, .. }) => {
            field(self::address(address), "proxyAddress")?;
            field(self::user(user), "proxyUser")
        }
        Some(Proxy::Jump { .. }) | None => Ok(()),
    }
}

pub fn host(h: &HostView) -> Result<()> {
    host_fields(&h.group, &h.label, &h.address, &h.user, h.proxy.as_ref())?;
    match &h.own {
        Some(o) => field(user(&o.user), "user"),
        None => Ok(()),
    }
}

/// A saved proxy's name and where it is.
pub fn proxy_fields(name: &str, kind: &ProxyKind) -> Result<()> {
    field(self::name(name), "name")?;
    match kind {
        ProxyKind::Socks5 { address, user, .. } | ProxyKind::Http { address, user, .. } => {
            field(self::address(address), "proxyAddress")?;
            field(self::user(user), "proxyUser")
        }
        ProxyKind::Vless { address, .. } => field(self::address(address), "proxyAddress"),
        // `host:port`, which the address rule covers.
        ProxyKind::Wireguard { endpoint, .. } => field(self::address(endpoint), "proxyAddress"),
    }
}

pub fn proxy(p: &ProxyView) -> Result<()> {
    proxy_fields(&p.name, &p.kind)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_host_names_or_ips() {
        for ok in ["example.com", "10.0.0.1", "::1", "[fe80::1%eth0]", "my_host-2.lan", "пример.рф", ""] {
            assert!(address(ok), "{ok}");
        }
        for bad in ["-oProxyCommand=x", "a b", "a;b", "a\nb", "$(x)", "a`b`", "host\u{202e}", "a/b", "a'b"] {
            assert!(!address(bad), "{bad:?}");
        }
    }

    #[test]
    fn users_have_no_spaces_or_shell_characters() {
        for ok in ["root", "deploy.bot", "me@corp.example", r"CORP\me", "user-1", ""] {
            assert!(user(ok), "{ok}");
        }
        for bad in ["-x", "a b", "a;b", "a$b", "a'b", "a\"b", "a\tb", "a\u{200b}b", "a%h", "a\nMatch exec x"] {
            assert!(!user(bad), "{bad:?}");
        }
    }

    #[test]
    fn names_have_no_hidden_characters() {
        assert!(name("Production (EU) – web"));
        assert!(!name("Prod\nMatch exec \"x\""));
        assert!(!name("invoice\u{202e}fdp.exe"));
        assert!(!name("a\u{2028}b"));
        assert_eq!(without_hidden("a\u{1b}[31mb\u{feff}"), "a[31mb");
    }

    #[test]
    fn a_host_says_which_field_is_wrong() {
        let e = host_fields("", "web", "10.0.0.1", "root", Some(&Proxy::Http { address: "p;x".into(), port: 1, user: String::new() })).unwrap_err();
        assert!(matches!(e, Error::InvalidField { ref field } if field == "proxyAddress"), "{e:?}");
        assert!(host_fields("Edge", "web", "10.0.0.1", "root", None).is_ok());
    }
}
