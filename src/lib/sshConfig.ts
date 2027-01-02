import type { Auth, Host, SavedProxy, SshKey } from "./types";
import { validAddress, validUser, withoutHidden } from "./valid";

// A team's hosts are written by other people, and an ssh config or a pasted command runs what
// it says: a value goes in only when it is valid, and quoted where ssh or a shell would read it
// as more than a word. The same as `crates/detour-core/src/export.rs`.

/** A name ssh takes after `Host`: letters, digits and `._+@:-`, nothing it reads as a pattern, a comment or another word. */
const alias = (label: string) => label.trim().replace(/[^\p{Alphabetic}\p{N}._+@:-]+/gu, "-") || "host";

/** A file name for a key, the same on every system. */
export const keyFileName = (name: string) => name.trim().replace(/[\s\p{Cc}\p{Cf}\u2028\u2029\\/:*?"<>|]+/gu, "-") || "key";

/** A value of an ssh config line: quoted when it has spaces or quotes, which ssh reads as more than one word. */
const arg = (s: string) => (/[\s"']/.test(s) ? `"${s.replace(/\\/g, "\\\\").replace(/"/g, '\\"')}"` : s);

/** An argument of a POSIX shell command, quoted when it holds more than plain characters. */
export const shellWord = (s: string) => (/^[A-Za-z0-9@%+=:,./_-]+$/.test(s) ? s : `'${s.replace(/'/g, `'\\''`)}'`);

/** An argument of a `ProxyCommand`: ssh runs it through the shell after expanding `%` tokens. */
const proxyWord = (s: string) => shellWord(s).replace(/%/g, "%%");

/** Who logs in: a team host may have your own login instead of the shared one. */
function login(h: Host): { user: string; auth: Auth } {
  return h.own?.active ? { user: h.own.user, auth: h.own.auth } : { user: h.user, auth: h.auth };
}

const safe = (h: Host) => validAddress(h.address) && validUser(login(h).user);

/** The keys these hosts log in with. */
export function keysOf(hosts: Host[], keys: SshKey[]): SshKey[] {
  const ids = new Set(hosts.map((h) => login(h).auth).flatMap((a) => (a.type === "key" ? [a.keyId] : [])));
  return keys.filter((k) => ids.has(k.id));
}

/** The hosts with the jump hosts they go through, which their entries name. */
export function withJumps(hosts: Host[], all: Host[]): Host[] {
  const out = [...hosts];
  for (let i = 0; i < out.length; i++) {
    const p = out[i].proxy;
    const jump = p?.type === "jump" ? all.find((h) => h.id === p.hostId) : undefined;
    if (jump && !out.includes(jump)) out.push(jump);
  }
  return out;
}

/**
 * The hosts as `~/.ssh/config` entries. A key file is where `keyPaths` says (by key id),
 * otherwise `~/.ssh/<key name>`. Passwords can't go into an ssh config.
 */
export function sshConfig(hosts: Host[], all: Host[], keys: SshKey[], proxies: SavedProxy[] = [], keyPaths: Record<string, string> = {}): string {
  // Hosts without a group first, then group by group, so a group's comment heads only its hosts.
  const list = withJumps(hosts, all).sort((a, b) => (a.group === b.group ? 0 : !a.group ? -1 : !b.group ? 1 : a.group.localeCompare(b.group)));
  const names = new Map<string, string>();
  const taken = new Set<string>();
  for (const h of list) {
    const base = alias(h.label);
    let name = base;
    for (let n = 2; taken.has(name.toLowerCase()); n++) name = `${base}-${n}`;
    taken.add(name.toLowerCase());
    names.set(h.id, name);
  }

  const blocks: string[] = [];
  let group: string | undefined;
  for (const h of list) {
    const lines: string[] = [];
    if (h.group && h.group !== group) lines.push(`# ${withoutHidden(h.group)}`);
    group = h.group;
    const { user, auth } = login(h);
    if (!safe(h)) {
      lines.push(`# ${names.get(h.id)}: left out, its address or user name has characters ssh would misread`);
      blocks.push(lines.join("\n"));
      continue;
    }
    lines.push(`Host ${names.get(h.id)}`, `  HostName ${h.address}`, `  User ${user}`);
    if (h.port !== 22) lines.push(`  Port ${h.port}`);
    if (auth.type === "key") {
      const key = keys.find((k) => k.id === auth.keyId);
      if (key) {
        const path = keyPaths[key.id] ?? `~/.ssh/${keyFileName(key.name)}`;
        lines.push(`  IdentityFile ${arg(path)}`);
        // Its certificate next to it, where the export saves it.
        if (key.certificate) lines.push(`  CertificateFile ${arg(`${path}-cert.pub`)}`);
        lines.push("  IdentitiesOnly yes");
      }
    }
    const saved = h.proxyId ? proxies.find((x) => x.id === h.proxyId) : undefined;
    // OpenSSH has no way through WireGuard or VLESS.
    if (saved && (saved.kind.type === "wireguard" || saved.kind.type === "vless")) lines.push(`  # Detour reaches it through ${saved.kind.type === "wireguard" ? "WireGuard" : "VLESS"} proxy "${withoutHidden(saved.name)}"`);
    const p = saved ? (saved.kind.type === "socks5" || saved.kind.type === "http" ? saved.kind : null) : h.proxy;
    if (p?.type === "jump") {
      const id = p.hostId;
      const jump = list.find((j) => j.id === id);
      const name = names.get(id);
      if (name) lines.push(jump && safe(jump) ? `  ProxyJump ${name}` : `  # goes through ${name}, which is left out`);
    } else if (p && (!validAddress(p.address) || (p.user && !validUser(p.user)))) {
      lines.push("  # its proxy is left out: its address or user name has characters ssh would misread");
    } else if (p?.type === "socks5") lines.push(`  ProxyCommand nc -X 5 -x ${proxyWord(`${p.address}:${p.port}`)} %h %p`);
    else if (p?.type === "http") lines.push(`  ProxyCommand nc -X connect -x ${proxyWord(`${p.address}:${p.port}`)}${p.user ? ` -P ${proxyWord(p.user)}` : ""} %h %p`);
    if (h.forwardAgent) lines.push("  ForwardAgent yes");
    if (h.oldAlgorithms) lines.push(...oldOptions(auth).map(([k, v]) => `  ${k} ${v}`));
    blocks.push(lines.join("\n"));
  }
  return blocks.join("\n\n") + "\n";
}

/** What turns on for `ssh` what an old device needs, as `old_options` in detour_core::export. */
const oldOptions = (auth: Host["auth"]): [string, string][] => [
  ["KexAlgorithms", "+diffie-hellman-group14-sha1,diffie-hellman-group-exchange-sha1,diffie-hellman-group1-sha1"],
  ["Ciphers", "+aes256-cbc,aes192-cbc,aes128-cbc"],
  ["HostKeyAlgorithms", "+ssh-rsa"],
  ...(auth.type === "password" ? [] : [["PubkeyAcceptedKeyTypes", "+ssh-rsa"] as [string, string]]),
];

/** One host as an `ssh` command; null when it or a host it goes through has an address or user name a shell or ssh would misread. */
export function sshCommand(h: Host, all: Host[]): string | null {
  if (!safe(h)) return null;
  const { user, auth } = login(h);
  const parts = ["ssh"];
  if (h.forwardAgent) parts.push("-A");
  if (h.oldAlgorithms) for (const [k, v] of oldOptions(auth)) parts.push("-o", `${k}=${v}`);
  // -J a,b: the first hop first.
  const hops: string[] = [];
  for (let at = h, n = 0; at.proxy?.type === "jump" && n < 8; n++) {
    const id = at.proxy.hostId;
    const jump = all.find((x) => x.id === id);
    if (!jump) break;
    if (!safe(jump)) return null;
    hops.unshift(`${login(jump).user}@${jump.address}${jump.port !== 22 ? `:${jump.port}` : ""}`);
    at = jump;
  }
  if (hops.length) parts.push("-J", shellWord(hops.join(",")));
  if (h.port !== 22) parts.push("-p", String(h.port));
  // Nothing after `--` is an option, whatever it starts with.
  parts.push("--", shellWord(`${user}@${h.address}`));
  return parts.join(" ");
}
