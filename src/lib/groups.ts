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

/** Moves a group before `before` (or last). */
export function moveGroup(ws: Workspace, vaultId: string, name: string, before: string | null): Workspace {
  const w = withRecords(ws, vaultId);
  const list = w.groups.filter((g) => g.vaultId === vaultId && g.name !== name).sort((a, b) => a.order - b.order);
  const at = before ? list.findIndex((g) => g.name === before) : list.length;
  const i = at < 0 ? list.length : at;
  const order = between(list[i - 1]?.order, list[i]?.order);
  return { ...w, groups: w.groups.map((g) => (g.vaultId === vaultId && g.name === name ? { ...g, order } : g)) };
}

/** A new empty group, last. */
export function addGroup(ws: Workspace, vaultId: string, name: string): Workspace {
  const w = withRecords(ws, vaultId);
  const last = Math.max(0, ...w.groups.filter((g) => g.vaultId === vaultId).map((g) => g.order));
  return { ...w, groups: [...w.groups, { id: uid("g"), vaultId, name, order: last + 1 }] };
}

/** Sets the way to a group's hosts for everyone in its vault: a proxy or a jump host (or neither). */
export function setGroupWay(ws: Workspace, vaultId: string, name: string, way: { proxyId?: string | null; jumpHostId?: string | null }): Workspace {
  const w = ws.groups.some((g) => g.vaultId === vaultId && g.name === name) ? ws : addGroup(ws, vaultId, name);
  const set = { proxyId: way.proxyId ?? undefined, jumpHostId: way.proxyId ? undefined : way.jumpHostId ?? undefined };
  return { ...w, groups: w.groups.map((g) => (g.vaultId === vaultId && g.name === name ? { ...g, ...set } : g)) };
}

/** Renames a group and the group of its hosts; this person's settings of it go along, as in the core. */
export function renameGroup(ws: Workspace, vaultId: string, from: string, to: string): Workspace {
  return {
    ...ws,
    groups: ws.groups.map((g) => (g.vaultId === vaultId && g.name === from ? { ...g, name: to } : g)),
    hosts: ws.hosts.map((h) => (h.vaultId === vaultId && nameOf(h) === from ? { ...h, group: to } : h)),
    groupPrefs: ws.groupPrefs.map((p) => (p.key === `${vaultId}/team:${from}` ? { ...p, key: `${vaultId}/team:${to}` } : p)),
  };
}

/** Removes a group; its hosts go to no group. */
export function removeGroup(ws: Workspace, vaultId: string, name: string): Workspace {
  return {
    ...ws,
    groups: ws.groups.filter((g) => !(g.vaultId === vaultId && g.name === name)),
    hosts: ws.hosts.map((h) => (h.vaultId === vaultId && nameOf(h) === name ? { ...h, group: "" } : h)),
  };
}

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
  return { ...host, user: g?.user || own?.user || host.user, auth: g?.auth ?? own?.auth ?? host.auth, own: undefined };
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

/** Moves a group of mine before another, or last of mine; my "No group" stays at the end. */
export function mineMoveGroup(layout: Layout, key: string, before: string | null): Layout {
  const named = layout.groups.filter((g) => g.name);
  const moving = named.find((g) => mineKey(g.id) === key);
  if (!moving) return layout;
  const rest = named.filter((g) => g !== moving);
  const target = before ? rest.find((g) => mineKey(g.id) === before) : undefined;
  rest.splice(target ? rest.indexOf(target) : rest.length, 0, moving);
  return { groups: [...rest, ...layout.groups.filter((g) => !g.name)] };
}

export const mineAdd = (layout: Layout, name: string): Layout => ({ groups: [...layout.groups, { id: uid("m"), name, hosts: [] }] });
export const mineRename = (layout: Layout, id: string, name: string): Layout => ({ groups: layout.groups.map((g) => (g.id === id ? { ...g, name } : g)) });
export const mineRemove = (layout: Layout, id: string): Layout => ({ groups: layout.groups.filter((g) => g.id !== id) });
