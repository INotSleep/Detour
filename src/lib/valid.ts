/**
 * What a host's and a proxy's fields may hold, as the core checks them (`crates/detour-core/src/valid.rs`).
 * They end up in ssh commands and ssh configs, and a team's are written by other people.
 */

/** Controls, Unicode format characters (bidi marks among them) and line and paragraph separators. */
const HIDDEN = /[\p{Cc}\p{Cf}\u2028\u2029]/u;
const HIDDEN_ALL = /[\p{Cc}\p{Cf}\u2028\u2029]/gu;

export const withoutHidden = (s: string) => s.replace(HIDDEN_ALL, "");

/** A name people read: a host's label or group, a proxy's name. */
export const validName = (s: string) => !HIDDEN.test(s);

/** A host name or an IP address; empty is "not set". */
export const validAddress = (s: string) => !s.startsWith("-") && /^[\p{Alphabetic}\p{N}._\-:[\]%]*$/u.test(s);

/** A user name: no spaces, hidden characters or characters a shell or ssh reads specially. */
export const validUser = (s: string) => !s.startsWith("-") && !/[\s"'`$;&|<>(){}[\]*?!#%=,]/u.test(s) && !HIDDEN.test(s);

/** The field of a host that can't be saved as it is, named as the core names it; null if none. */
export function hostProblem(h: { group: string; label: string; address: string; user: string; proxy?: { type: string; address?: string; user?: string } | null }) {
  if (!validName(h.group)) return "group";
  if (!validName(h.label)) return "label";
  if (!validAddress(h.address.trim())) return "address";
  if (!validUser(h.user.trim())) return "user";
  if (h.proxy && h.proxy.type !== "jump") {
    if (!validAddress(h.proxy.address ?? "")) return "proxyAddress";
    if (!validUser(h.proxy.user ?? "")) return "proxyUser";
  }
  return null;
}
