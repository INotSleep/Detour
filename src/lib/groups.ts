// Groups of hosts in their order, and moving hosts and groups around.

import { isNoGroup } from "../components/common";
import { uid } from "./store";
import type { Group, GroupPrefs, Host, Layout, MyGroup, Workspace } from "./types";

/** A group as the host list shows it: its record if it has one, its hosts in order. */
export interface ListedGroup {
  /** Tells groups apart, including a group of mine and a shared one of the same name. */
  key: string;
  /** The group's name; "" for hosts without one. */
  name: string;
  record?: Group;
  /** A group of this person's own grouping. */
  mine?: MyGroup;
  hosts: Host[];
}

export const sharedKey = (name: string) => `s:${name}`;
export const mineKey = (id: string) => `m:${id}`;

/** Between the names of a group's path (`detour_core::groups`): a group's name is `ORG 1 / Firewalls`. */
export const SEPARATOR = " / ";

/** A group and those it is in, from the nearest; nothing for no group. */
export function groupsUp(name: string): string[] {
  const out: string[] = [];
  for (let n = name; n; ) {
    out.push(n);
    const at = n.lastIndexOf(SEPARATOR);
    n = at > 0 ? n.slice(0, at) : "";
  }
  return out;
}

/** The group a group is in; "" at the top. */
export const parentOf = (name: string) => groupsUp(name)[1] ?? "";
/** A group's own name, without those it is in. */
export const leafOf = (name: string) => (parentOf(name) ? name.slice(parentOf(name).length + SEPARATOR.length) : name);
export const joined = (parent: string, leaf: string) => (parent ? parent + SEPARATOR + leaf : leaf);
/** Whether `name` is `group` or a group inside it. */
export const within = (name: string, group: string) => name === group || name.startsWith(group + SEPARATOR);
/** `name` after the group `from` became `to`. */
const rebase = (name: string, from: string, to: string) => (within(name, from) ? to + name.slice(from.length) : name);

/** A path as typed, tidied: no empty names in it, one space around each slash that parts them. */
export const cleanPath = (typed: string) => typed.split(/\s+\/(?=\s)|\s+\/$|^\/\s+/).map((n) => n.trim()).filter(Boolean).join(SEPARATOR);

/** Whether there is such a group: listed, or only groups inside it are. Case aside, as people read names. */
export const groupExists = (names: string[], name: string) => names.some((n) => within(n.toLowerCase(), name.toLowerCase()));

/** The names of a vault's groups, from their records and hosts. */
const namesOf = (ws: Workspace, vaultId: string) => [
  ...new Set([...ws.groups.filter((g) => g.vaultId === vaultId).map((g) => g.name), ...ws.hosts.filter((h) => h.vaultId === vaultId).map(nameOf)]),
].filter(Boolean);

/** Whether a group can go into `parent`: not into itself, nor where there is one of its name. */
export function canMoveGroup(names: string[], name: string, parent: string): boolean {
  if (parent === parentOf(name)) return true;
  return !within(parent, name) && !groupExists(names, joined(parent, leafOf(name)));
}

/** Where the groups inside `name` go when it is removed: one level up, numbered next to a namesake. */
function lifted(names: string[], name: string): (n: string) => string {
  const parent = parentOf(name);
  const rest = names.filter((n) => !within(n, name));
  const moved = new Map<string, string>();
  for (const n of names) {
    if (n === name || !within(n, name)) continue;
    // The group right inside `name` that this one is, or is in.
    const child = groupsUp(n).find((g) => parentOf(g) === name)!;
    if (moved.has(child)) continue;
    const to = joined(parent, leafOf(child));
    let free = to;
    for (let i = 2; groupExists([...rest, ...moved.values()], free); i++) free = `${to} ${i}`;
    moved.set(child, free);
  }
  return (n) => {
    const child = groupsUp(n).find((g) => moved.has(g));
    return child ? rebase(n, child, moved.get(child)!) : n;
  };
}

const nameOf = (h: Host) => (isNoGroup(h.group) ? "" : h.group);

/** Hosts by their order; those without one keep the order they come in, after the rest. */
export function sortHosts(hosts: Host[]): Host[] {
  return hosts
    .map((h, i) => ({ h, i }))
    .sort((a, b) => (a.h.order ?? Infinity) - (b.h.order ?? Infinity) || a.i - b.i)
    .map((x) => x.h);
}

/**
 * The groups of a vault in order: those with a record by their order (empty ones too),
 * then groups only hosts name, by name, then hosts without a group.
 */
export function listGroups(hosts: Host[], groups: Group[], withEmpty = true): ListedGroup[] {
  const byName = new Map<string, Host[]>();
  for (const h of hosts) byName.set(nameOf(h), [...(byName.get(nameOf(h)) ?? []), h]);
  const recorded = [...groups].sort((a, b) => a.order - b.order);
  const out: ListedGroup[] = recorded.filter((g) => withEmpty || byName.has(g.name)).map((g) => ({ key: sharedKey(g.name), name: g.name, record: g, hosts: sortHosts(byName.get(g.name) ?? []) }));
  const known = new Set(recorded.map((g) => g.name));
  const rest = [...byName.keys()].filter((n) => n && !known.has(n)).sort((a, b) => a.localeCompare(b));
  out.push(...rest.map((name) => ({ key: sharedKey(name), name, hosts: sortHosts(byName.get(name)!) })));
  if (byName.has("")) out.push({ key: sharedKey(""), name: "", hosts: sortHosts(byName.get("")!) });
  return out;
}

/** A group in the tree of groups: under the one it is in. */
export interface TreeGroup extends ListedGroup {
  /** Its own name, without those it is in. */
  label: string;
  /** How many groups it is inside. */
  depth: number;
  /** Its hosts and those of the groups inside it. */
  total: number;
  /** Whether there are groups inside it. */
  inner: boolean;
  /** Only groups inside it name it: it has no hosts or record of its own. */
  implied: boolean;
}

/** Groups as a tree, each followed by those inside it; of one level, in the order they are listed. */
export function asTree(listed: ListedGroup[]): TreeGroup[] {
  const named = new Map(listed.filter((g) => g.name).map((g) => [g.name, g]));
  // A group stands where it is listed; one that isn't, where the first group inside it is.
  const place = new Map<string, number>();
  listed.forEach((g, i) => groupsUp(g.name).forEach((n) => (n === g.name || (!named.has(n) && !place.has(n))) && place.set(n, i)));
  const inside = new Map<string, string[]>();
  for (const n of place.keys()) inside.set(parentOf(n), [...(inside.get(parentOf(n)) ?? []), n]);
  const out: TreeGroup[] = [];
  const add = (name: string, depth: number): number => {
    const g = named.get(name) ?? { key: `i:${name}`, name, hosts: [] };
    const children = (inside.get(name) ?? []).sort((a, b) => place.get(a)! - place.get(b)!);
    const row: TreeGroup = { ...g, label: leafOf(name), depth, total: g.hosts.length, inner: children.length > 0, implied: !named.has(name) };
    out.push(row);
    for (const c of children) row.total += add(c, depth + 1);
    return row.total;
  };
  for (const n of (inside.get("") ?? []).sort((a, b) => place.get(a)! - place.get(b)!)) add(n, 0);
  const none = listed.filter((g) => !g.name).map((g) => ({ ...g, label: "", depth: 0, total: g.hosts.length, inner: false, implied: false }));
  return [...out, ...none];
}

/** A number between two places (either may be missing). */
function between(a: number | undefined, b: number | undefined): number {
  if (a === undefined && b === undefined) return 1;
  if (a === undefined) return b! - 1;
  if (b === undefined) return a + 1;
  return (a + b) / 2;
}

/**
 * Moves a host into `group` before `before` (or last). Hosts of that group without a place get
 * one first, in the order they are shown, so the move lands where it was dropped.
 */
export function moveHost(ws: Workspace, vaultId: string, hostId: string, group: string, before: string | null): Workspace {
  const moving = ws.hosts.find((h) => h.id === hostId);
  if (!moving) return ws;
  const target = sortHosts(ws.hosts.filter((h) => h.vaultId === vaultId && h.id !== hostId && nameOf(h) === group));
  const places = new Map<string, number>();
  if (target.some((h) => h.order == null)) target.forEach((h, i) => places.set(h.id, i + 1));
  const placeOf = (h: Host) => places.get(h.id) ?? h.order ?? undefined;
  const at = before ? target.findIndex((h) => h.id === before) : target.length;
  const i = at < 0 ? target.length : at;
  const order = between(i > 0 ? placeOf(target[i - 1]!) : undefined, i < target.length ? placeOf(target[i]!) : undefined);
  return {
    ...ws,
    hosts: ws.hosts.map((h) => (h.id === hostId ? { ...h, group, order } : places.has(h.id) ? { ...h, order: places.get(h.id)! } : h)),
  };
}

/** Records for every group shown, so each has a place to keep. */
function withRecords(ws: Workspace, vaultId: string): Workspace {
  const listed = listGroups(ws.hosts.filter((h) => h.vaultId === vaultId), ws.groups.filter((g) => g.vaultId === vaultId)).filter((g) => g.name);
  const missing = listed.filter((g) => !g.record);
  if (!missing.length) return ws;
  const last = Math.max(0, ...ws.groups.filter((g) => g.vaultId === vaultId).map((g) => g.order));
  const added: Group[] = missing.map((g, i) => ({ id: uid("g"), vaultId, name: g.name, order: last + i + 1 }));
  return { ...ws, groups: [...ws.groups, ...added] };
}

/**
 * Moves a group, with the groups inside it, before `before` (or last) in `parent` (where it is,
 * if not given; "" for the top). It stays where it is when `canMoveGroup` says no.
 */
export function moveGroup(ws: Workspace, vaultId: string, name: string, before: string | null, parent = parentOf(name)): Workspace {
  if (!canMoveGroup(namesOf(ws, vaultId), name, parent)) return ws;
  const to = joined(parent, leafOf(name));
  const w = withRecords(to === name ? ws : renameGroup(withRecords(ws, vaultId), vaultId, name, to), vaultId);
  const all = w.groups.filter((g) => g.vaultId === vaultId).sort((a, b) => a.order - b.order);
  const branch = all.filter((g) => within(g.name, to));
  const rest = all.filter((g) => !within(g.name, to));
  const orders = ordersAt(rest, before, parent, branch.length);
  const placed = new Map(branch.map((g, i) => [g.id, orders[i]!]));
  return { ...w, groups: w.groups.map((g) => (placed.has(g.id) ? { ...g, order: placed.get(g.id)! } : g)) };
}

/** Places for `n` groups next to each other: before the branch of `before`, else after all in `parent`. */
function ordersAt(rest: Group[], before: string | null, parent: string, n: number): number[] {
  let at = before === null ? -1 : rest.findIndex((g) => within(g.name, before));
  if (at < 0) at = parent ? rest.findLastIndex((g) => within(g.name, parent)) + 1 || rest.length : rest.length;
  const [lo, hi] = [rest[at - 1]?.order, rest[at]?.order];
  const first = lo ?? (hi ?? n + 1) - n - 1;
  const step = hi === undefined ? 1 : (hi - first) / (n + 1);
  return Array.from({ length: n }, (_, i) => first + step * (i + 1));
}

/** A new group, last; one that only groups inside it named gets a record where it stands. */
export function addGroup(ws: Workspace, vaultId: string, name: string): Workspace {
  const w = withRecords(ws, vaultId);
  const all = w.groups.filter((g) => g.vaultId === vaultId).sort((a, b) => a.order - b.order);
  // One that only its hosts named has just got its record.
  if (all.some((g) => g.name === name)) return w;
  const at = all.findIndex((g) => within(g.name, name));
  const order = at < 0 ? between(all.at(-1)?.order, undefined) : between(all[at - 1]?.order, all[at]!.order);
  return { ...w, groups: [...w.groups, { id: uid("g"), vaultId, name, order }] };
}

/** Sets the way to a group's hosts for everyone in its vault: a proxy or a jump host (or neither). */
export function setGroupWay(ws: Workspace, vaultId: string, name: string, way: { proxyId?: string | null; jumpHostId?: string | null }): Workspace {
  const w = ws.groups.some((g) => g.vaultId === vaultId && g.name === name) ? ws : addGroup(ws, vaultId, name);
  const set = { proxyId: way.proxyId ?? undefined, jumpHostId: way.proxyId ? undefined : way.jumpHostId ?? undefined };
  return { ...w, groups: w.groups.map((g) => (g.vaultId === vaultId && g.name === name ? { ...g, ...set } : g)) };
}

/**
 * Renames a group (its whole path): the groups inside it, the hosts of all of them and this
 * person's settings go along, as in the core.
 */
export function renameGroup(ws: Workspace, vaultId: string, from: string, to: string): Workspace {
  return renamed(ws, vaultId, (name) => rebase(name, from, to));
}

/**
 * Removes a group: its hosts and the groups inside it move one level up. One that has a
 * namesake there gets a number: joined with it, its hosts would log in the way of the other.
 */
export function removeGroup(ws: Workspace, vaultId: string, name: string): Workspace {
  const lift = lifted(namesOf(ws, vaultId), name);
  const w = { ...ws, groups: ws.groups.filter((g) => !(g.vaultId === vaultId && g.name === name)) };
  return renamed(w, vaultId, (n) => (n === name ? parentOf(name) : lift(n)));
}

/** Gives the vault's groups other names: their records, hosts and this person's settings. */
function renamed(ws: Workspace, vaultId: string, to: (name: string) => string): Workspace {
  const prefix = `${vaultId}/team:`;
  return {
    ...ws,
    groups: ws.groups.map((g) => (g.vaultId === vaultId && to(g.name) !== g.name ? { ...g, name: to(g.name) } : g)),
    hosts: ws.hosts.map((h) => (h.vaultId === vaultId && nameOf(h) && to(nameOf(h)) !== nameOf(h) ? { ...h, group: to(nameOf(h)) } : h)),
    groupPrefs: ws.groupPrefs.map((p) => {
      const name = p.key.startsWith(prefix) ? p.key.slice(prefix.length) : "";
      // Settings of a removed group stay with its name, for when it is brought back.
      return name && to(name) && to(name) !== name && !ws.groupPrefs.some((x) => x.key === prefix + to(name)) ? { ...p, key: prefix + to(name) } : p;
    }),
  };
}

/**
 * Takes back a change of the groups (`before` → `after`): what still is as the change left it
 * goes to what it was; what changed since stays.
 */
export function undoGroups(now: Workspace, before: Workspace, after: Workspace): Workspace {
  const was = { groups: byId(before.groups), hosts: byId(before.hosts) };
  const left = { groups: byId(after.groups), hosts: byId(after.hosts) };
  const back = <T extends { id: string }>(x: T, was: Map<string, T>, left: Map<string, T>, fields: (keyof T)[]): T => {
    const [b, a] = [was.get(x.id), left.get(x.id)];
    if (!b || !a) return x;
    const changed = fields.filter((f) => a[f] !== b[f] && x[f] === a[f]);
    return changed.length ? { ...x, ...Object.fromEntries(changed.map((f) => [f, b[f]])) } : x;
  };
  const here = byId(now.groups);
  const removed = before.groups.filter((g) => !left.groups.has(g.id) && !here.has(g.id));
  const keys = new Map(before.groupPrefs.flatMap((p, i) => (after.groupPrefs[i] && after.groupPrefs[i].key !== p.key ? [[after.groupPrefs[i].key, p.key] as const] : [])));
  return {
    ...now,
    groups: [...now.groups.map((g) => back(g, was.groups, left.groups, ["name", "order"])), ...removed],
    hosts: now.hosts.map((h) => back(h, was.hosts, left.hosts, ["group", "order"])),
    groupPrefs: now.groupPrefs.map((p) => (keys.has(p.key) ? { ...p, key: keys.get(p.key)! } : p)),
  };
}

const byId = <T extends { id: string }>(list: T[]) => new Map(list.map((x) => [x.id, x]));

/** What a host takes from its groups, as connecting does: the proxy or jump host and the login, and from which group. */
export interface FromGroups {
  proxy?: { vault: string; id: string; group: string };
  jump?: { hostId: string; group: string };
  login?: { prefs: GroupPrefs; group: string };
}

/**
 * This person's settings of the group of mine a host is in come first, then theirs of its shared
 * group (each setting on its own), then the host's own; the shared group's proxy is the last resort.
 * What a group lacks comes from the nearest group above it that has it.
 */
export function fromGroups(ws: Workspace, host: Host): FromGroups {
  const v = host.vaultId;
  const layout = ws.layouts[v]?.groups ?? [];
  const mineG = layout.find((g) => g.hosts.includes(host.id));
  const above = mineG ? groupsUp(mineG.name).slice(1).flatMap((n) => layout.find((g) => g.name === n) ?? []) : [];
  const places = [
    ...(mineG ? [mineG, ...above] : []).map((g) => ({ key: `${v}/mine:${g.id}`, group: g.name })),
    ...groupsUp(nameOf(host)).map((n) => ({ key: `${v}/team:${n}`, group: n })),
  ];
  const levels = places.flatMap(({ key, group }) => ws.groupPrefs.filter((p) => p.key === key).map((prefs) => ({ prefs, group })));
  const out: FromGroups = {};
  // A group's jump host is no way to itself, nor once it is gone.
  const jumpable = (id: string | null | undefined) => !!id && id !== host.id && ws.hosts.some((h) => h.id === id && h.vaultId === v);
  const proxied = levels.find((l) => l.prefs.proxy || l.prefs.jump);
  if (proxied?.prefs.proxy) out.proxy = { ...proxied.prefs.proxy, group: proxied.group };
  else if (proxied && jumpable(proxied.prefs.jump)) out.jump = { hostId: proxied.prefs.jump!, group: proxied.group };
  if (!out.proxy && !out.jump && !host.proxyId && !host.proxy) {
    for (const name of groupsUp(nameOf(host))) {
      const shared = ws.groups.find((g) => g.vaultId === v && g.name === name);
      if (shared?.proxyId) out.proxy = { vault: v, id: shared.proxyId, group: name };
      else if (jumpable(shared?.jumpHostId)) out.jump = { hostId: shared!.jumpHostId!, group: name };
      if (out.proxy || out.jump) break;
    }
  }
  const login = levels.find((l) => l.prefs.auth || l.prefs.user);
  if (login) out.login = login;
  return out;
}

/** The host as it logs in: user and auth from a group's login of this person's, else their own
 *  login while it is on, else the host's (what the core's `login_in` picks). */
export function asLoggedIn(ws: Workspace, host: Host): Host {
  const g = fromGroups(ws, host).login?.prefs;
  const own = host.own?.active ? host.own : undefined;
  return { ...host, user: g?.user || own?.user || host.user, auth: g?.auth ?? own?.auth ?? host.auth, agentKeys: own ? own.agentKeys : host.agentKeys, own: undefined };
}

/** The user a host is logged in as. */
export function loginUser(ws: Workspace, host: Host): string {
  return asLoggedIn(ws, host).user;
}

/* ---------- this person's own grouping of a team's hosts ---------- */

/** The section of hosts in none of this person's groups; in a layout, the group with no name keeps its order. */
export const MINE_NONE = mineKey("none");

/**
 * Groups of mine in their order, then my own "No group": its hosts in my order, then hosts placed
 * nowhere yet (new ones) in the shared order. Shared groups are not mixed in.
 */
export function listMine(hosts: Host[], layout: Layout, groups: Group[], withEmpty = true): ListedGroup[] {
  const byId = new Map(hosts.map((h) => [h.id, h]));
  const placed = new Set<string>();
  const take = (ids: string[]) => ids.map((id) => byId.get(id)).filter((h): h is Host => !!h && !placed.has(h.id) && !!placed.add(h.id));
  const out: ListedGroup[] = [];
  for (const g of layout.groups) {
    if (!g.name) continue;
    const list = take(g.hosts);
    if (withEmpty || list.length) out.push({ key: mineKey(g.id), name: g.name, mine: g, hosts: list });
  }
  const none = layout.groups.find((g) => !g.name);
  const ordered = take(none?.hosts ?? []);
  const rest = listGroups(hosts.filter((h) => !placed.has(h.id)), groups, false).flatMap((g) => g.hosts);
  const list = [...ordered, ...rest];
  if (list.length) out.push({ key: MINE_NONE, name: "", mine: none, hosts: list });
  return out;
}

/** A grouping of mine that starts as the shared one. */
export function layoutFrom(hosts: Host[], groups: Group[]): Layout {
  return { groups: listGroups(hosts, groups, true).filter((g) => g.name).map((g) => ({ id: uid("m"), name: g.name, hosts: g.hosts.map((h) => h.id) })) };
}

/** Moves a host into a group of mine, or into my "No group", before `before` (or last). */
export function mineMoveHost(layout: Layout, listed: ListedGroup[], hostId: string, key: string, before: string | null): Layout {
  const groups: MyGroup[] = layout.groups.map((g) => ({ ...g, hosts: g.hosts.filter((id) => id !== hostId) }));
  let target = groups.find((g) => g.name && mineKey(g.id) === key);
  if (key === MINE_NONE) {
    // Keep the whole section in the order shown, so the host lands where it was dropped.
    const shown = (listed.find((g) => g.key === MINE_NONE)?.hosts ?? []).map((h) => h.id).filter((id) => id !== hostId);
    target = groups.find((g) => !g.name);
    if (target) target.hosts = shown;
    else groups.push((target = { id: uid("m"), name: "", hosts: shown }));
  }
  if (!target) return layout;
  const at = before ? target.hosts.indexOf(before) : -1;
  target.hosts.splice(at < 0 ? target.hosts.length : at, 0, hostId);
  return { groups };
}

/** Moves a group of mine, with those inside it, before another (or last) in `parent`; my "No group" stays at the end. */
export function mineMoveGroup(layout: Layout, key: string, before: string | null, parent?: string): Layout {
  const named = layout.groups.filter((g) => g.name);
  const moving = named.find((g) => mineKey(g.id) === key);
  if (!moving) return layout;
  const into = parent ?? parentOf(moving.name);
  if (!canMoveGroup(named.map((g) => g.name), moving.name, into)) return layout;
  const to = joined(into, leafOf(moving.name));
  const branch = named.filter((g) => within(g.name, moving.name)).map((g) => ({ ...g, name: rebase(g.name, moving.name, to) }));
  const rest = named.filter((g) => !within(g.name, moving.name));
  const target = before ? rest.find((g) => mineKey(g.id) === before)?.name : undefined;
  let at = target ? rest.findIndex((g) => within(g.name, target)) : -1;
  if (at < 0) at = into ? rest.findLastIndex((g) => within(g.name, into)) + 1 || rest.length : rest.length;
  rest.splice(at, 0, ...branch);
  return { groups: [...rest, ...layout.groups.filter((g) => !g.name)] };
}

export const mineAdd = (layout: Layout, name: string): Layout => ({ groups: [...layout.groups, { id: uid("m"), name, hosts: [] }] });

/** Renames a group of mine (its whole path), with those inside it. */
export function mineRename(layout: Layout, id: string, name: string): Layout {
  const from = layout.groups.find((g) => g.id === id)?.name;
  return from ? { groups: layout.groups.map((g) => (g.id === id ? { ...g, name } : { ...g, name: g.name ? rebase(g.name, from, name) : g.name })) } : layout;
}

/** Removes a group of mine: its hosts and the groups inside it move one level up, from the top to "No group". */
export function mineRemove(layout: Layout, id: string): Layout {
  const gone = layout.groups.find((g) => g.id === id);
  if (!gone) return layout;
  const lift = lifted(layout.groups.map((g) => g.name).filter(Boolean), gone.name);
  const parent = parentOf(gone.name);
  const groups = layout.groups.filter((g) => g !== gone).map((g) => ({ ...g, name: g.name === gone.name ? g.name : lift(g.name) }));
  if (!parent || !gone.hosts.length) return { groups };
  const into = groups.find((g) => g.name === parent);
  // The one above has no record of its own yet: only its path was named.
  return into ? { groups: groups.map((g) => (g === into ? { ...g, hosts: [...g.hosts, ...gone.hosts] } : g)) } : { groups: [...groups, { id: uid("m"), name: parent, hosts: gone.hosts }].sort((a, b) => Number(!a.name) - Number(!b.name)) };
}
