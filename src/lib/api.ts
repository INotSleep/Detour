// The only place the UI talks to the backend.
//
// In the Tauri window everything goes to the Detour core, a process of its own
// that the window starts when none runs (see src-tauri). In a plain browser
// (vite dev) everything is demo data, so the UI can be developed without the
// Rust side.

import { tr } from "../i18n";
import { Channel, invoke as tauriInvoke, isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { readText, writeText } from "@tauri-apps/plugin-clipboard-manager";
import { open, save } from "@tauri-apps/plugin-dialog";
import { openUrl } from "@tauri-apps/plugin-opener";
import { fakeKeyMaterial, parseCertificate, parsePrivateKey } from "./keys";
import { mockSecrets, mockWorkspace } from "./mockData";
import { mockFiles } from "./mockFiles";
import { mockLocal } from "./mockLocal";
import type { ActivityItem, AgentMark, Coll, Conflict, Group, GroupPrefs, Host, KeyCertificate, Layout, Level, OwnLogin, Problem, ProxyKind, ProxySecret, Role, SavedProxy, Snippet, SshKey, Tunnel } from "./types";
import { demoSync } from "./mockSync";

export interface CoreInfo {
  coreVersion: string;
  os: string;
  /** The core that runs, when it is another version than the window (until it restarts). */
  runningVersion?: string | null;
}

/** Errors from detour-core, see `detour_core::Error`. */
export type CoreError =
  | { kind: "locked" | "alreadyInitialized" | "notInitialized" | "wrongMasterPassword" | "passphraseRequired" | "wrongPassphrase" | "agentUnavailable" }
  | { kind: "invalidCertificate" | "certificateMismatch" }
  | { kind: "notFound"; what: string }
  | { kind: "invalidKey"; reason: string }
  | { kind: "needSecret"; secret: SecretKind; prompt: string }
  | { kind: "authFailed"; secret: SecretKind | null }
  /** The server asks for more than the saved login, and no one could be asked. */
  | { kind: "loginStep"; prompt: string }
  | { kind: "loginRefused" | "loginClosed" }
  /** ssh-agent has the key (its name for it) and didn't sign; `security`: it is on a security key. */
  | { kind: "agentRefused"; key: string; security: boolean }
  /** The server didn't take the key alone, and its certificate ran out or isn't valid yet. */
  | { kind: "certificateNotValid"; name: string }
  | { kind: "hostKeyUnknown"; fingerprint: string; via?: string }
  | { kind: "hostKeyChanged"; expected: string; actual: string; via?: string }
  | { kind: "jumpNeedsLogin"; via: string }
  /** `old`: it has old ones, which can be allowed for the host (or the one on the way, `via`). */
  | { kind: "noCommonAlgorithms"; offered: string; old: boolean; via?: string }
  /** `unsupported:<what>` names what the proxy uses that Detour can't. */
  | { kind: "proxy"; reason: string }
  | { kind: "jumpLoop" }
  | { kind: "unreachable"; endpoint: string }
  | { kind: "connect" | "io" | "internal"; message: string }
  | { kind: "invalidId"; reason: string }
  | { kind: "forbidden" | "notATeamVault" | "folderNotEmpty" | "rootChanged" | "alreadyMember" }
  | { kind: "notASyncVault" | "invalidCode" | "codeExpired" | "syncHasTeams" | "syncExists" | "syncHasRecords" | "syncDamaged" }
  | { kind: "syncDeletes"; count: number }
  | { kind: "wrongFilePassword" | "notADetourFile" | "noAddressColumn" | "newerFile" | "keyInUse" | "repoKeyMissing" }
  | { kind: "git"; message: string }
  | { kind: "drive"; provider: string; message: string }
  | { kind: "driveSignIn"; provider: string; account?: string }
  | { kind: "driveNoAccess"; provider: string }
  | { kind: "portBusy" | "forwardRefused"; port: number }
  | { kind: "unavailable"; path: string }
  /** The system or an antivirus doesn't let Detour write there; `program` is what to allow (Windows). */
  | { kind: "cantWrite"; path: string; program?: string; message: string }
  | { kind: "sftp"; message: string }
  | { kind: "cancelled" }
  | { kind: "notTrusted"; window?: boolean }
  | { kind: "invalidField"; field: string }
  | { kind: "coreUnknown" | "coreBusy" };

export type SecretKind = "password" | "passphrase";

export function isCoreError(e: unknown): e is CoreError {
  return typeof e === "object" && e !== null && "kind" in e;
}

/** Fingerprints the user trusted during one login, for a host and the hosts on the way to it. */
export const trustMore = (trusted: string | null | undefined, fingerprint: string) => (trusted ? `${trusted},${fingerprint}` : fingerprint);

/** Human text for an error, for toasts and inline messages. */
export function errorText(e: unknown): string {
  if (!isCoreError(e)) return e instanceof Error ? e.message : String(e);
  const t = tr().common.errors;
  switch (e.kind) {
    case "locked": return t.locked;
    case "alreadyInitialized": return t.alreadyInitialized;
    case "notInitialized": return t.notInitialized;
    case "wrongMasterPassword": return t.wrongMasterPassword;
    case "notFound": return t.notFound(e.what);
    case "invalidKey": return keyReason(e.reason);
    case "passphraseRequired": return t.passphraseRequired;
    case "wrongPassphrase": return t.wrongPassphrase;
    case "invalidCertificate": return t.invalidCertificate;
    case "certificateMismatch": return t.certificateMismatch;
    case "needSecret": return e.prompt;
    case "authFailed": return e.secret === "password" ? t.wrongPassword : e.secret === "passphrase" ? t.wrongPassphrase : t.keyRejected;
    case "loginStep": return t.loginStep(e.prompt.split("\n").pop()?.replace(/[:：]\s*$/, "") ?? "");
    case "loginRefused": return t.loginRefused;
    case "loginClosed": return t.loginClosed;
    case "certificateNotValid": return t.certificateNotValid(e.name);
    case "agentRefused": return e.security ? t.securityKeyRefused(e.key) : t.agentRefused(e.key);
    case "hostKeyUnknown": return t.hostKeyUnknown;
    case "hostKeyChanged": return t.hostKeyChanged;
    case "unreachable": return t.unreachable(e.endpoint);
    case "agentUnavailable": return t.agentUnavailable;
    case "invalidId": return e.reason.includes("recovery") ? t.invalidRecoveryKey : t.invalidId;
    case "forbidden": return t.forbidden;
    case "notATeamVault": return t.notATeamVault;
    case "folderNotEmpty": return t.folderNotEmpty;
    case "rootChanged": return t.rootChanged;
    case "alreadyMember": return t.alreadyMember;
    case "notASyncVault": return t.notASyncVault;
    case "invalidCode": return t.invalidCode;
    case "codeExpired": return t.codeExpired;
    case "wrongFilePassword": return t.wrongFilePassword;
    case "notADetourFile": return t.notADetourFile;
    case "noAddressColumn": return t.noAddressColumn;
    case "newerFile": return t.newerFile;
    case "keyInUse": return t.keyInUse;
    case "repoKeyMissing": return t.repoKeyMissing;
    case "syncHasTeams": return t.syncHasTeams;
    case "syncExists": return t.syncExists;
    case "syncHasRecords": return t.syncHasRecords;
    case "syncDamaged": return t.syncDamaged;
    case "syncDeletes": return t.syncDeletes(e.count);
    case "notTrusted": return t.notTrusted;
    case "coreUnknown": return t.coreUnknown;
    case "coreBusy": return t.coreBusy;
    case "invalidField": return e.field === "address" || e.field === "user" || e.field === "proxyAddress" || e.field === "proxyUser" ? t.invalidField[e.field] : t.invalidField.name;
    case "unavailable": return t.unavailable(e.path);
    case "cantWrite": return t.cantWrite(e.path, e.program);
    case "git": return gitReason(e.message);
    case "portBusy": return t.portBusy(e.port);
    case "forwardRefused": return t.forwardRefused(e.port);
    case "sftp": return e.message.endsWith("already exists") ? t.fileExists : e.message;
    case "cancelled": return t.cancelled;
    case "jumpNeedsLogin": return t.jumpNeedsLogin;
    case "noCommonAlgorithms": return e.old ? (e.via ? t.oldAlgorithmsVia : t.oldAlgorithms) : t.noCommonAlgorithms(e.offered);
    case "jumpLoop": return t.jumpLoop;
    case "proxy": return proxyReason(e.reason);
    case "connect": return e.message === "connection lost" ? t.connectionLost : e.message;
    case "driveSignIn": return e.account ? tr().teams.drive.signInNeededAs(driveNames[e.provider as DriveProvider] ?? e.provider, e.account) : tr().teams.drive.signInNeeded(driveNames[e.provider as DriveProvider] ?? e.provider);
    case "driveNoAccess": return tr().teams.drive.noAccess(driveNames[e.provider as DriveProvider] ?? e.provider);
    case "drive": return `${driveNames[e.provider as DriveProvider] ?? e.provider}: ${e.message}`;
    default: return e.message;
  }
}

function gitReason(message: string) {
  const t = tr().common.errors.git;
  if (message.includes("repository address")) return t.badAddress;
  if (message.includes("key or ssh-agent")) return t.needKey;
  if (message.includes("keeps changing")) return t.keepsChanging;
  if (message.includes("github sign-in needed")) return t.githubSignIn;
  if (message.includes("github app has no access")) return t.githubNoAccess;
  if (message.includes("github sign-in expired")) return t.githubCodeExpired;
  if (message.includes("github sign-in denied")) return t.githubDenied;
  if (message.includes("token rejected")) return t.tokenRejected;
  if (message.includes("use https")) return t.httpsOnly;
  if (message.includes("only for github.com")) return t.githubOnly;
  if (message.includes("not a smart Git server")) return t.notGit;
  if (message.includes("repository not found")) return t.notFound;
  if (message.includes("unsafe")) return t.unsafe;
  if (/not found|does not appear|not a git repository/i.test(message)) return t.notFound;
  return t.other(message);
}

function proxyReason(reason: string) {
  const t = tr().common.errors.proxy;
  if (reason.startsWith("unsupported:")) return t.unsupported(reason.slice("unsupported:".length));
  return reason in t ? (t[reason as keyof typeof t] as string) : t.protocol;
}

function keyReason(reason: string) {
  const t = tr().common.errors.key;
  if (reason.startsWith("this is a public key")) return t.public;
  if (reason.startsWith("PuTTY")) return t.putty;
  return t.notKey;
}

/* ---------- shapes exchanged with detour-core ---------- */

type HostView = Omit<Host, "vaultId" | "online" | "access">;
type KeyView = Omit<SshKey, "vaultId" | "access">;
type SnippetView = Omit<Snippet, "vaultId" | "access">;
type TunnelView = Omit<Tunnel, "vaultId" | "state" | "error" | "access">;
type ProxyView = Omit<SavedProxy, "vaultId" | "access">;
type GroupView = Omit<Group, "vaultId" | "access">;

/** A proxy read from a link or a config. */
export interface ParsedProxy {
  name: string;
  kind: ProxyKind;
  secrets: Partial<Record<ProxySecret, string>>;
}

export interface VaultView {
  hosts: HostView[];
  keys: KeyView[];
  snippets: SnippetView[];
  tunnels: TunnelView[];
  proxies: ProxyView[];
  groups: GroupView[];
}

export interface PersonalData {
  hosts: Host[];
  keys: SshKey[];
  snippets: Snippet[];
  tunnels: Tunnel[];
  proxies: SavedProxy[];
  groups: Group[];
}

const PERSONAL = "personal";

export function fromView(v: VaultView, vaultId = PERSONAL): PersonalData {
  return {
    hosts: v.hosts.map((h) => ({ ...h, vaultId })),
    keys: v.keys.map((k) => ({ ...k, vaultId })),
    snippets: v.snippets.map((s) => ({ ...s, vaultId })),
    tunnels: v.tunnels.map((t) => ({ ...t, vaultId, state: "off" })),
    proxies: (v.proxies ?? []).map((p) => ({ ...p, vaultId })),
    groups: (v.groups ?? []).map((g) => ({ ...g, vaultId })),
  };
}

export function toView(d: PersonalData): VaultView {
  return {
    hosts: d.hosts.map(({ vaultId: _v, os: _o, online: _on, access: _a, own: _w, ...h }) => h),
    keys: d.keys.map(({ vaultId: _v, access: _a, ...k }) => k),
    snippets: d.snippets.map(({ vaultId: _v, access: _a, ...s }) => s),
    tunnels: d.tunnels.map(({ vaultId: _v, state: _s, error: _e, access: _a, connections: _c, ...t }) => t),
    proxies: d.proxies.map(({ vaultId: _v, access: _a, ...p }) => p),
    groups: d.groups.map(({ vaultId: _v, access: _a, ...g }) => g),
  };
}

/* ---------- teams ---------- */

/** detour_core::team::TeamView */
export interface TeamView {
  id: string;
  name: string;
  path: string;
  joined: boolean;
  removed: boolean;
  myRole: Role | null;
  members: { id: string; name: string; role: Role; recovery: boolean; fingerprint: string; isYou: boolean }[];
  data: VaultView;
  /** Who has which access to the records you can see. */
  access: { coll: Coll; record: string; member: string; level: Level }[];
  conflicts: Conflict[];
  activity: Omit<ActivityItem, "vaultId">[];
  problems: Problem[];
  /** This person's own grouping of the team's hosts. */
  layout?: Layout | null;
  /** Team kept in Git or a cloud drive: how mirroring it goes. `url` is the repository or "OneDrive: Detour/Team". */
  remote: { url: string; kind?: "git" | DriveProvider; pending: boolean; error: CoreError | null; syncedAt: number | null } | null;
  /** The same for every member who read the same entries. */
  stateFingerprint: string;
}

/** detour_core::team::history::ChangeView: one thing a log entry changed. */
export interface TeamChange {
  kind: "created" | "changed" | "deleted" | "restored" | "access" | "teamCreated" | "teamRenamed" | "memberAdded" | "memberChanged" | "memberRemoved";
  coll: Coll | null;
  record: string | null;
  name: string;
  /** Metadata fields set, with their new values. */
  fields: Record<string, unknown>;
  /** Secret fields set: named, never shown. */
  secrets: string[];
  member: string | null;
  level: Level | null;
  /** Written but not accepted: it changed nothing, and its values are not given. */
  rejected?: boolean;
}

/** detour_core::team::history::LogEntryView */
export interface TeamLogEntry {
  entry: string;
  at: number;
  author: string;
  authorName: string;
  isYou: boolean;
  device: string;
  thisDevice: boolean;
  changes: TeamChange[];
}

/** What a team goes back to (detour_core::team::history::Rollback). */
export type Rollback =
  | { kind: "at"; at: number }
  | { kind: "undo"; entry: string }
  | { kind: "without"; device: string | null; author: string | null; after: number }
  | { kind: "record"; record: string; entry: string }
  | { kind: "restore"; record: string };

export interface RollbackItem {
  coll: Coll;
  record: string;
  name: string;
  action: "restore" | "remove" | "change";
  /** `from` and `to` are never filled for a secret. */
  fields: { field: string; secret: boolean; from: unknown; to: unknown }[];
  allowed: boolean;
}

export interface DeletedRecord {
  coll: Coll;
  record: string;
  name: string;
  at: number;
  authorName: string;
  isYou: boolean;
}

/** How to reach a team's Git repository: over SSH a personal key or ssh-agent, over HTTPS a token. */
export type GitAuth = { type: "key"; keyId: string } | { type: "agent" } | { type: "password" };

/** A repository address and how to log in to it. */
export interface GitLogin {
  url: string;
  auth: GitAuth;
  /** HTTPS only. */
  token?: string;
  /** HTTPS: log in with this device's GitHub sign-in instead of `token`. */
  github?: boolean;
}

/** A cloud drive Detour keeps vaults in. */
export type DriveProvider = "onedrive" | "gdrive" | "dropbox";

/** A folder in a drive (detour_core::drive::DriveRemote): what the ids mean is the drive's business. */
export interface DriveFolderRef {
  provider: DriveProvider;
  id: string;
  drive?: string | null;
  /** Its path or name, to show. */
  label: string;
  link?: string | null;
  /** The account it is reached with (any of the drive's when unset). */
  account?: string | null;
}

export interface DriveAccount {
  provider: DriveProvider;
  account: string;
  /** False once the drive refused to renew the sign-in: sign in again. */
  signedIn: boolean;
}

/** How to sign in: a code to enter on a page (OneDrive), or a page to open (Google Drive, Dropbox). */
export type DriveStart = { kind: "device"; userCode: string; verificationUri: string; interval: number } | { kind: "browser"; url: string; paste: boolean };
export type DrivePoll = { status: "pending" } | { status: "slowDown" } | { status: "done"; account: string } | { status: "expired" } | { status: "denied" };

export interface DriveListing {
  folder: DriveFolderRef;
  folders: { id: string; drive?: string | null; name: string; shared: boolean }[];
}

export const driveNames: Record<DriveProvider, string> = { onedrive: "OneDrive", gdrive: "Google Drive", dropbox: "Dropbox" };

/* demo stand-ins for cloud drives (plain browser) */
const demoDrive = {
  accounts: [] as DriveAccount[],
  polls: 0,
  folders: { "": ["Detour", "Documents", "Photos"], Detour: ["Team", "Personal"] } as Record<string, string[]>,
};

/** The code a person enters on GitHub to sign this device in (detour_core::github::DeviceCode). */
export interface GithubCode {
  deviceCode: string;
  userCode: string;
  verificationUri: string;
  expiresIn: number;
  interval: number;
}

export type GithubPoll = { status: "pending" } | { status: "slowDown"; interval: number } | { status: "done"; user: string };

/* demo stand-ins for signing in with GitHub (plain browser) */
const demoGithub = { user: null as string | null, polls: 0, installed: false };

export interface TeamEntry {
  id: string;
  path: string;
  view: TeamView | null;
  /** JSON of a CoreError */
  error: string | null;
}

export interface VaultInfo {
  id: string;
  root: string;
  rootFingerprint: string;
}

export interface MyId {
  detourId: string;
  fingerprint: string;
}

/* ---------- sessions ---------- */

/** A file or folder on a server, see `detour_core::sftp::FileEntry`. */
export interface FileEntry {
  name: string;
  kind: "file" | "dir" | "link";
  size: number;
  /** Unix ms */
  modified: number | null;
  permissions: number | null;
}

/** A team joined on another device of this person and not here (detour_core::store::PendingTeam). */
export interface PendingTeam {
  teamId: string;
  name: string;
  root: string;
  /** A team in Git joins here by itself; a team in a folder needs the folder on this device. */
  url: string | null;
  /** A team in a drive joins here by itself once this device is signed in to the drive. */
  drive: DriveFolderRef | null;
  error: CoreError | null;
}

/** A host ~/.ssh/config names (detour_core::store::ImportHost). */
export interface ImportHost {
  alias: string;
  address: string;
  port: number;
  user: string;
  keyFile: string | null;
  jumps: string[];
  unsupported: "proxyCommand" | null;
  /** ForwardAgent is on for it. */
  forwardAgent: boolean;
  exists: boolean;
  keyMissing: boolean;
  /** A field a host of the vault can't hold (its own or a host's it goes through): it isn't imported. */
  invalid?: string;
}

/** What goes into a Detour file besides the hosts. */
export interface FileInclude {
  passwords: boolean;
  keys: boolean;
  proxies: boolean;
  knownHosts: boolean;
  groups: boolean;
}

/** How many of each a Detour file carries. */
export interface FileCounts {
  hosts: number;
  passwords: number;
  keys: number;
  proxies: number;
  knownHosts: number;
  groups: number;
}

/** A host in a Detour file, against this person's vault. */
export interface FileHost {
  id: string;
  label: string;
  address: string;
  port: number;
  user: string;
  group: string;
  via: string | null;
  exists: boolean;
}

/** Another SSH client Detour reads hosts from (detour_core::foreign::Client). */
export type ForeignClient = "putty" | "kitty" | "mobaxterm" | "securecrt" | "csv" | "sshConfig";

/** A host as another client keeps it, against the personal vault. */
export interface ForeignHost {
  key: string;
  label: string;
  address: string;
  port: number;
  user: string;
  group: string;
  keyFile: string | null;
  hasPassword: boolean;
  jump: { key: string | null; address: string; port: number; user: string } | null;
  tunnels: { kind: "local" | "remote" | "dynamic"; bindPort: number; target: string | null }[];
  exists: boolean;
  keyMissing: boolean;
  /** A field a host of the vault can't hold (its own or a host's it goes through): it isn't imported. */
  invalid?: string;
}

export interface ImportPreview {
  configPath: string;
  configFound: boolean;
  hosts: ImportHost[];
  knownNew: number;
  knownDifferent: number;
  knownHashed: number;
}

/** Where the personal vault syncs and how that goes (detour_core::store::SyncStatus). */
export interface SyncInfo {
  enabled: boolean;
  /** The folder, the repository's URL, or the drive's folder. */
  location: string | null;
  git: boolean;
  /** "folder", "git", or the drive. */
  storage?: "folder" | "git" | DriveProvider | null;
  /** The drive folder, when it syncs through a cloud drive. */
  drive?: DriveFolderRef | null;
  pending: boolean;
  error: CoreError | null;
  syncedAt: number | null;
  problems: Problem[];
}

/** A one-time code another device of this person joins with. */
export interface Pairing {
  code: string;
  expiresAt: number;
}

/** Where to sync: a folder, a repository, or a drive folder. */
export type SyncPlace = { path: string } | GitLogin | { drive: DriveFolderRef };

/** A program that edits files (the core's Editor). */
export interface Editor {
  name: string;
  path: string;
}

/** A local file picked to upload. */
export interface LocalFile {
  /** Path on this computer; in a plain browser just the name. */
  path: string;
  name: string;
}

type OnProgress = (done: number, total: number) => void;

export interface SessionCallbacks {
  onData: (bytes: Uint8Array) => void;
  onClosed: (exitStatus: number | null) => void;
}

export interface OpenedSession {
  sessionId: string;
  pinnedFingerprint: string | null;
}

/* ---------- demo backend (browser, team vaults) ---------- */

/** What the demo's agents ask (`?agentAsk`, `?agentCommand`). */
function demoAgentAsks(): AgentRequest[] {
  const host = { vaultId: "acme", hostId: "h10", label: "api-1", team: "Acme Infra" };
  if (/[?&]agentAsk\b/.test(location.search)) return [{ id: "r1", at: Date.now(), agent: "Claude Code", type: "access", hosts: [host], scopes: ["connect", "files:read"], snippets: [], everySnippet: false, ttl: "1d", reason: null }];
  // Every host of the demo at once: how the request looks when an agent asks for many.
  if (/[?&]agentAskMany\b/.test(location.search)) {
    const ws = mockWorkspace();
    const hosts = ws.hosts.map((h) => ({ vaultId: h.vaultId, hostId: h.id, label: h.label, team: ws.vaults.find((v) => v.id === h.vaultId && v.kind === "team")?.name ?? null }));
    const snippets = ws.snippets.slice(0, 2).map((x) => ({ vaultId: x.vaultId, id: x.id, name: x.name, team: ws.vaults.find((v) => v.id === x.vaultId && v.kind === "team")?.name ?? null }));
    return [{ id: "r3", at: Date.now(), agent: "Claude Code", type: "access", hosts, scopes: ["connect", "snippets:run"], snippets, everySnippet: false, ttl: "2h", reason: "Find out why the API returns 502 on every host" }];
  }
  if (/[?&]agentCommand\b/.test(location.search)) return [{ id: "r2", at: Date.now(), agent: "Claude Code", type: "command", tokenId: "t1", host, command: "systemctl restart api" }];
  return [];
}

const demoUnlocked = () => !/[?&](setup|locked)\b/.test(location.search);

/** The demo's stand-in for the core's check of a certificate. */
async function demoCertificate(text: string): Promise<KeyCertificate> {
  const c = await parseCertificate(text);
  if (!c) throw { kind: "invalidCertificate" } satisfies CoreError;
  return c;
}

function demoKey(vaultId: string, name: string, algorithm: SshKey["algorithm"], privateKey: string, passphrase: string | null, remember: boolean): SshKey {
  const m = fakeKeyMaterial(algorithm === "rsa" ? "rsa" : "ed25519", name);
  const id = `k${Date.now().toString(36)}`;
  mockSecrets.privateKeys.set(id, privateKey || m.privateKey);
  if (passphrase && remember) mockSecrets.keyPassphrases.set(id, passphrase);
  return {
    id,
    vaultId,
    name,
    algorithm,
    bits: algorithm === "rsa" ? 4096 : undefined,
    fingerprint: m.fingerprint,
    publicKey: m.publicKey,
    hasPassphrase: !!passphrase,
    passphraseSaved: !!passphrase && remember,
    createdAt: Date.now(),
  };
}

/* ---------- the core ---------- */

/** What the window does itself; everything else is a method of the core. */
const WINDOW_COMMANDS = new Set(["core_info", "core_me", "write_text_file", "local_home", "local_list", "local_mkdir", "local_trash", "open_local", "editors", "terminal_fonts", "open_with", "edit_copy_path", "edit_copy_modified", "edit_copy_done", "plain_name", "mark_downloaded", "mcp_clients", "mcp_client_set", "mcp_client_token", "tray_set", "app_quit", "window_attention", "open_web_link", "cli_status", "cli_install", "window_failure", "core_restart", "updated_by_system"]);

/**
 * Calls the core with the arguments its method takes. A `Channel` among them becomes
 * the method's stream: terminal output, transfer progress.
 */
function invoke<T>(cmd: string, args: Record<string, unknown> = {}): Promise<T> {
  if (WINDOW_COMMANDS.has(cmd)) return tauriInvoke<T>(cmd, args);
  const key = Object.keys(args).find((k) => args[k] instanceof Channel);
  if (!key) return tauriInvoke<T>("core_call", { method: cmd, params: args });
  const { [key]: channel, ...params } = args;
  return tauriInvoke<T>("core_stream", { method: cmd, params, channel });
}

/** A key ssh-agent has (detour_core::agent::SystemKey). */
export interface SystemKey {
  fingerprint: string;
  name: string;
  algorithm: string;
  /** It is on a security key (FIDO): signing waits for a touch. */
  security: boolean;
}

/** Something that changed in the core because of someone else (the CLI, an agent, sync). */
export interface CoreEvent {
  name: string;
  data: unknown;
}

/** A terminal session the core holds (detour_daemon::sessions::SessionInfo). */
export interface CoreSession {
  id: string;
  vaultId: string;
  hostId: string;
  owner: { type: "user" } | { type: "agent"; tokenId: string; agent: string };
  startedAt: number;
  /** Ends with the client that opened it (`detour ssh`): not a tab of the window. */
  transient: boolean;
  /** The file its output is being written to. */
  recording?: string;
}

/** What an AI agent may do with a token (detour_core::tokens::Scope). */
export type AgentScope = "connect" | "exec" | "files:read" | "files:write" | "tunnels" | "vault:edit" | "hostkeys:new" | "snippets:run" | "snippets:edit";
export const AGENT_SCOPES: AgentScope[] = ["connect", "exec", "files:read", "files:write", "tunnels", "vault:edit", "hostkeys:new", "snippets:run", "snippets:edit"];
/** Snippets an access names: every one, a vault's (its later ones too) or one by one. */
export type AgentSnippetReach = { type: "all" } | { type: "vault"; vaultId: string } | { type: "one"; vaultId: string; id: string };
/** A snippet as an agent's request names it. */
export interface AgentSnippet {
  vaultId: string;
  id: string;
  name: string;
  team: string | null;
}
/** Hosts a token reaches by what they are in (detour_core::tokens::Reach): hosts added there later too. */
export type AgentReach = { type: "all" } | { type: "vault"; vaultId: string } | { type: "group"; vaultId: string; name: string } | { type: "myGroup"; vaultId: string; id: string };
export type AgentTtl = "2h" | "1d" | "7d" | "never";
export interface AgentHost {
  vaultId: string;
  hostId: string;
  label: string;
  /** The team it is in; none for the personal vault. */
  team: string | null;
}

/** Something an agent waits on the person for (detour_daemon::agents::PendingView). */
export type AgentRequest = { id: string; at: number; agent: string } & (
  | { type: "access"; hosts: AgentHost[]; scopes: AgentScope[]; snippets: AgentSnippet[]; everySnippet: boolean; ttl: AgentTtl; reason: string | null }
  | { type: "command"; tokenId: string; host: AgentHost; command: string }
);

/** An agent's token, as Settings → Agents shows it. */
export interface AgentToken {
  id: string;
  agent: string;
  /** Every host it reaches now. */
  hosts: AgentHost[];
  /** The hosts it names itself, and what it reaches by what hosts are in. */
  named: AgentHost[];
  reach: AgentReach[];
  scopes: AgentScope[];
  /** The snippets it names, and those named one by one as they are called. */
  snippets: AgentSnippetReach[];
  snippetNames: AgentSnippet[];
  createdAt: number;
  expiresAt: number | null;
  expired: boolean;
  lastUsed: number | null;
}

/** A command an agent ran in its session (detour_daemon::sessions::Run). */
export interface AgentRun {
  id: number;
  command: string;
  startedAt: number;
  finishedAt: number | null;
  exitStatus: number | null;
  timedOut: boolean;
  output: string;
}

/** An AI client on this computer (detour_core::mcp_clients::ClientState). */
export interface McpClient {
  id: string;
  name: string;
  installed: boolean;
  added: boolean;
  /** It starts this Detour (not one from another place). */
  current: boolean;
  config: string;
}

/** Output of a session: bytes as they come, then its end. */
function sessionChannel(cb: SessionCallbacks) {
  const ch = new Channel<ArrayBuffer | { closed: true; exitStatus: number | null }>();
  ch.onmessage = (m) => {
    // A handler that throws would stop the channel for good: Tauri waits for that message forever.
    try {
      if (m instanceof ArrayBuffer) cb.onData(new Uint8Array(m));
      else if (m && typeof m === "object" && "closed" in m) cb.onClosed(m.exitStatus);
    } catch (e) {
      console.error("session event failed", e);
    }
  };
  return ch;
}

/* ---------- files helpers ---------- */

function progressChannel(onProgress: OnProgress) {
  const ch = new Channel<{ done: number; total: number }>();
  ch.onmessage = (m) => onProgress(m.done, m.total);
  return ch;
}

function baseName(path: string) {
  return path.split(/[\\/]/).pop() || path;
}

const demoDelay = (ms: number) => new Promise((r) => setTimeout(r, ms));
const demoUsers = new Map<string, string>();
const demoUser = (id: string) => demoUsers.get(id) ?? "demo";
const demoCancelled = new Set<string>();
const demoPicked = new Map<string, number>();

function demoLocal(files: File[]): LocalFile[] {
  return files.map((f) => {
    demoPicked.set(f.name, f.size);
    return { path: f.name, name: f.name };
  });
}

/** A transfer at about 40 MB/s, at least a second long. */
async function demoTransfer(transfer: string, total: number, onProgress: OnProgress) {
  const ms = Math.max(1000, (total / 40_000_000) * 1000);
  const start = Date.now();
  for (;;) {
    if (demoCancelled.delete(transfer)) throw { kind: "cancelled" } satisfies CoreError;
    const t = Math.min(1, (Date.now() - start) / ms);
    onProgress(Math.round(total * t), total);
    if (t >= 1) return;
    await demoDelay(100);
  }
}

/* ---------- api ---------- */

const real = isTauri();
/** Installed as a Flatpak (the window says so before the page loads): it has no updater, and the sandbox can't start other programs. */
const flatpak = real && (window as { __DETOUR_FLATPAK__?: boolean }).__DETOUR_FLATPAK__ === true;

/* Demo agents: an access given ahead, and the AI clients of a typical computer. */
let demoTokens: AgentToken[] = [
  {
    id: "t1",
    agent: "Claude Code",
    hosts: [],
    named: [],
    reach: [{ type: "group", vaultId: "acme", name: "Staging" }],
    scopes: ["exec", "files:read", "hostkeys:new"],
    snippets: [],
    snippetNames: [],
    createdAt: Date.now() - 86_400_000 * 3,
    expiresAt: null,
    expired: false,
    lastUsed: Date.now() - 600_000,
  },
];
const demoClients: McpClient[] = [
  { id: "claude-code", name: "Claude Code", installed: true, added: true, current: true, config: "" },
  { id: "codex", name: "Codex", installed: true, added: true, current: true, config: "" },
];

export const api = {
  /** True inside the Tauri window. */
  real,
  /** In the Flatpak sandbox: no built-in updates, no other programs to open files in. */
  flatpak,

  /** Does this vault live in detour-core (as opposed to demo data)? */
  usesCore(_vaultId: string) {
    return real;
  },

  async coreInfo(): Promise<CoreInfo | null> {
    return real ? invoke<CoreInfo>("core_info") : null;
  },

  /** The MCP bundle an agent's server last came from, and whether it needs updating. */
  mcpBundle(): Promise<{ version: string; launcher: number; stale: boolean } | null> {
    return real ? invoke("mcp_bundle") : Promise.resolve(null);
  },

  /** Stops the core that runs (sessions and tunnels end) and starts the window's version. */
  coreRestart(): Promise<void> {
    return real ? invoke("core_restart") : Promise.resolve();
  },

  /** Asks where to save and writes the file. Returns where it went, or null if cancelled. */
  async saveTextFile(defaultName: string, contents: string): Promise<string | null> {
    const path = await api.pickSavePath(defaultName);
    if (path) await api.writeTextFile(path, contents);
    return path;
  },

  /** Asks where to save a file; null if cancelled. The demo keeps the name. */
  async pickSavePath(defaultName: string): Promise<string | null> {
    return real ? save({ defaultPath: defaultName }) : defaultName;
  },

  /** Writes a file at a path from pickSavePath; the demo downloads it. */
  async writeTextFile(path: string, contents: string): Promise<void> {
    if (real) return invoke("write_text_file", { path, contents });
    const url = URL.createObjectURL(new Blob([contents], { type: "text/plain" }));
    const a = Object.assign(document.createElement("a"), { href: url, download: baseName(path) });
    a.click();
    URL.revokeObjectURL(url);
  },

  /** The demo's key files: downloads, named as the export names them. */
  async keyFilesSave(dir: string, keys: { key: SshKey; name: string }[]): Promise<string[]> {
    for (const { key, name } of keys) {
      await api.writeTextFile(name, await api.keyExport(key, null));
      if (key.certificate) await api.writeTextFile(`${name}-cert.pub`, `${key.certificate.line}
`);
    }
    return keys.flatMap(({ key, name }) => [`${dir}${name}`, ...(key.certificate ? [`${dir}${name}-cert.pub`] : [])]);
  },

  /** Hosts of a vault as ~/.ssh/config entries, made by the core; with `keyDir` their keys are saved there. */
  hostsExport(vaultId: string, hostIds: string[], keyDir: string | null): Promise<{ config: string; keyFiles: string[] }> {
    return invoke("hosts_export", { vaultId, hostIds, keyDir });
  },

  /** How many passwords, keys, proxies, server keys and groups a Detour file of these hosts would carry. */
  hostsFileCounts(vaultId: string, hostIds: string[]): Promise<FileCounts> {
    return invoke("hosts_file_counts", { vaultId, hostIds });
  },

  /** Saves hosts to a Detour file sealed with `password`. */
  hostsFileExport(vaultId: string, hostIds: string[], include: FileInclude, password: string, path: string): Promise<{ path: string; counts: FileCounts }> {
    return invoke("hosts_file_export", { vaultId, hostIds, include, password, path });
  },

  /** Asks for a Detour file to open; null if cancelled. */
  async pickDetourFile(): Promise<string | null> {
    if (!real) return "hosts.detour";
    const r = await open({ multiple: false, directory: false, filters: [{ name: "Detour", extensions: ["detour"] }] });
    return typeof r === "string" ? r : null;
  },

  /** What a Detour file holds, opened with its password; "already added" as against `vaultId`. */
  hostsFileOpen(path: string, password: string, vaultId: string): Promise<{ hosts: FileHost[]; counts: FileCounts }> {
    return invoke("hosts_file_open", { path, password, vaultId });
  },

  /** Takes the chosen hosts of a Detour file into a vault (the personal one or a team's); its server keys only with `knownHosts`. */
  hostsFileImport(path: string, password: string, hostIds: string[], knownHosts: boolean, vaultId: string): Promise<{ hosts: number; keys: number; proxies: number; known: number }> {
    return invoke("hosts_file_import", { path, password, hostIds, knownHosts, vaultId });
  },

  /* vault */

  /** `trusted`: the core knows this window as Detour's own; one that doesn't is restarted, never told the master password. */
  async vaultStatus(): Promise<{ initialized: boolean; unlocked: boolean; trusted?: boolean }> {
    if (real) return invoke("vault_status");
    return { initialized: !/[?&]setup\b/.test(location.search), unlocked: demoUnlocked(), trusted: !/[?&]coreUnknown\b/.test(location.search) };
  },

  async vaultCreate(masterPassword: string): Promise<VaultView | null> {
    if (real) return invoke("vault_create", { masterPassword });
    return null;
  },

  async vaultUnlock(masterPassword: string): Promise<VaultView | null> {
    if (real) return invoke("vault_unlock", { masterPassword });
    if (masterPassword === "wrong") throw { kind: "wrongMasterPassword" } satisfies CoreError;
    return null;
  },

  async vaultGet(): Promise<VaultView> {
    return invoke("vault_get");
  },

  async vaultLock(): Promise<void> {
    if (real) await invoke("vault_lock");
  },

  async vaultChangeMasterPassword(current: string, next: string): Promise<void> {
    if (real) await invoke("vault_change_master_password", { current, new: next });
  },

  /** `base` is the vault as this window last saw it: only what changed since goes in. */
  async vaultPut(data: PersonalData, base?: PersonalData): Promise<VaultView> {
    return invoke("vault_put", { update: toView(data), base: base ? toView(base) : null });
  },

  /* hosts */

  async hostSetPassword(host: Host, password: string | null): Promise<void> {
    if (api.usesCore(host.vaultId)) return invoke("host_set_password", { vaultId: host.vaultId, hostId: host.id, password });
    if (password) mockSecrets.hostPasswords.set(host.id, password);
    else mockSecrets.hostPasswords.delete(host.id);
  },

  /** A saved password to show or copy: the shared one, or with `own` your own login for a team host. */
  async hostPassword(host: Host, own = false): Promise<string | null> {
    if (api.usesCore(host.vaultId)) return invoke("host_password", { vaultId: host.vaultId, hostId: host.id, own });
    return mockSecrets.hostPasswords.get(host.id) ?? null;
  },

  async hostForgetKey(vaultId: string, hostId: string): Promise<void> {
    await invoke("host_forget_key", { vaultId, hostId });
  },

  /* keys */

  async keyGenerate(vaultId: string, name: string, algorithm: "ed25519" | "rsa", passphrase: string | null, remember: boolean): Promise<SshKey> {
    if (api.usesCore(vaultId)) return { ...(await invoke<KeyView>("key_generate", { vaultId, name, algorithm, passphrase, remember })), vaultId };
    await new Promise((r) => setTimeout(r, algorithm === "rsa" ? 1200 : 300));
    return demoKey(vaultId, name, algorithm, "", passphrase, remember);
  },

  /** With `certificate`, the key comes with it (it must be the key's own). */
  async keyImport(vaultId: string, name: string, text: string, passphrase: string | null, remember: boolean, certificate: string | null = null): Promise<SshKey> {
    if (api.usesCore(vaultId)) return { ...(await invoke<KeyView>("key_import", { vaultId, name, text, passphrase, remember, certificate })), vaultId };
    const parsed = parsePrivateKey(text);
    if (!parsed.ok) throw { kind: "invalidKey", reason: parsed.error } satisfies CoreError;
    if (/ENCRYPTED|aes256/.test(text) && !passphrase) throw { kind: "passphraseRequired" } satisfies CoreError;
    const cert = certificate ? await demoCertificate(certificate) : undefined;
    return { ...demoKey(vaultId, name, parsed.algorithm, text.trim(), passphrase, remember), certificate: cert };
  },

  /** Gives a key its OpenSSH certificate; null removes it. */
  async keySetCertificate(key: SshKey, certificate: string | null): Promise<SshKey> {
    if (api.usesCore(key.vaultId)) return { ...(await invoke<KeyView>("key_set_certificate", { vaultId: key.vaultId, keyId: key.id, certificate })), vaultId: key.vaultId, access: key.access };
    // The demo's keys are made up, so whether it is theirs can't be checked here.
    return { ...key, certificate: certificate ? await demoCertificate(certificate) : undefined };
  },

  async keyExport(key: SshKey, passphrase: string | null): Promise<string> {
    if (api.usesCore(key.vaultId)) return invoke("key_export", { vaultId: key.vaultId, keyId: key.id, passphrase });
    return mockSecrets.privateKeys.get(key.id) ?? "";
  },

  async keySetPassphrase(key: SshKey, current: string | null, next: string | null, remember: boolean): Promise<SshKey> {
    if (api.usesCore(key.vaultId)) return { ...(await invoke<KeyView>("key_set_passphrase", { vaultId: key.vaultId, keyId: key.id, current, new: next, remember })), vaultId: key.vaultId };
    const saved = mockSecrets.keyPassphrases.get(key.id);
    if (key.hasPassphrase && !saved && !current) throw { kind: "passphraseRequired" } satisfies CoreError;
    if (next && remember) mockSecrets.keyPassphrases.set(key.id, next);
    else mockSecrets.keyPassphrases.delete(key.id);
    return { ...key, hasPassphrase: !!next, passphraseSaved: !!next && remember };
  },

  /** The keys ssh-agent has now. */
  async sshAgentKeys(): Promise<SystemKey[]> {
    if (real) return invoke("ssh_agent_keys");
    return [
      { fingerprint: "SHA256:carry", name: "YubiKey 5C (carry)", algorithm: "sk-ssh-ed25519@openssh.com", security: true },
      { fingerprint: "SHA256:backup", name: "YubiKey 5 (backup)", algorithm: "sk-ssh-ed25519@openssh.com", security: true },
      { fingerprint: "SHA256:laptop", name: "anna@laptop", algorithm: "ssh-ed25519", security: false },
    ];
  },

  /* sessions (detour-core only) */

  async sessionOpen(
    args: { vaultId: string; hostId: string; secret: string | null; trustFingerprint: string | null; agentKey: string | null; cols: number; rows: number },
    cb: SessionCallbacks,
  ): Promise<OpenedSession> {
    return invoke("session_open", { args, onEvent: sessionChannel(cb) });
  },

  /** What the person typed for a login's step (`login.step`), one answer for each prompt; null gives the login up. */
  loginAnswer(id: number, answers: string[] | null): Promise<void> {
    return real ? invoke("login_answer", { id, answers }) : Promise.resolve();
  },

  /** Shows a session the core already holds: its recent output, then what follows. */
  sessionAttach(sessionId: string, cb: SessionCallbacks): Promise<void> {
    return invoke("session_attach", { sessionId, onEvent: sessionChannel(cb) });
  },

  sessionsList(): Promise<CoreSession[]> {
    return real ? invoke("sessions_list") : Promise.resolve([]);
  },

  /** Events of the core; returns a way to stop listening. */
  onCoreEvent(cb: (e: CoreEvent) => void): () => void {
    if (!real) {
      // A login's second step in the demo: `?loginStep` asks for a code, `?loginStep=wait` waits for an approval, `?loginStep=touch` for a security key.
      const step = new URLSearchParams(location.search).get("loginStep");
      if (step !== null) {
        const key = step === "touch" ? { name: "YubiKey 5C (carry)", security: true } : undefined;
        const prompts = step === "wait" || key ? [] : [{ text: "Verification code:", echo: true }];
        const timer = setTimeout(() => cb({ name: "login.step", data: { id: 1, label: "web-01", user: "deploy", address: "10.0.4.11", text: "", prompts, again: step === "again", agent: step === "agent" ? "Claude Code" : undefined, key } }), 400);
        return () => clearTimeout(timer);
      }
      // The demo's terminal asking to use Detour (`?terminalAsk`), as `detour` in a new terminal does.
      if (!/[?&]terminalAsk\b/.test(location.search)) return () => {};
      const timer = setTimeout(() => cb({ name: "trust.requested", data: { id: 1, terminal: { name: "pwsh.exe", pid: 4812, host: "WindowsTerminal.exe" } } }), 400);
      return () => clearTimeout(timer);
    }
    const stop = listen<CoreEvent>("core-event", (e) => cb(e.payload));
    return () => void stop.then((f) => f());
  },

  /** Auto-lock runs in the core, so it locks with or without a window. */
  coreSettingsSet(autoLockMinutes: number): Promise<void> {
    return real ? invoke("settings_set", { autoLockMinutes }) : Promise.resolve();
  },

  /** Answers a terminal that asked to use Detour (`detour` run in a terminal not trusted yet). */
  trustAnswer(id: number, allow: boolean): Promise<void> {
    return real ? invoke("trust_answer", { id, allow }) : Promise.resolve();
  },

  /** A snippet an agent changed that the person hasn't said to run yet: who and when, or null. */
  snippetMark(s: Snippet): Promise<AgentMark | null> {
    return real ? invoke("snippet_mark", { vaultId: s.vaultId, id: s.id }) : Promise.resolve(s.byAgent ?? null);
  },

  /** The person saw what such a snippet runs and runs it: the mark goes. */
  snippetAck(s: Snippet): Promise<void> {
    return real ? invoke("snippet_ack", { vaultId: s.vaultId, id: s.id }) : Promise.resolve();
  },

  /** What agents wait on: requests for access, commands of tokens that ask each time. */
  agentsPending(): Promise<AgentRequest[]> {
    return real ? invoke("agents_pending") : Promise.resolve(demoAgentAsks());
  },

  /** Allows or denies a request; for access the person may keep fewer hosts and rights. Returns the new token. */
  agentsAnswer(id: string, allow: boolean, opts: { ttl?: AgentTtl; scopes?: AgentScope[]; hosts?: { vaultId: string; hostId: string }[]; reach?: AgentReach[]; snippets?: AgentSnippetReach[]; always?: boolean } = {}): Promise<{ tokenId: string; token: string } | null> {
    if (!real) return Promise.resolve(null);
    return invoke("agents_answer", { id, allow, ...opts });
  },

  agentsList(): Promise<AgentToken[]> {
    return real ? invoke("agents_list") : Promise.resolve(demoTokens.map((t) => ({ ...t })));
  },

  /** Makes (no `id`) or changes an access ahead of any request; a new one comes back with its token, once. */
  agentsSet(rule: { id?: string; agent?: string; reach: AgentReach[]; hosts: { vaultId: string; hostId: string }[]; scopes: AgentScope[]; snippets?: AgentSnippetReach[]; ttl?: AgentTtl }): Promise<{ tokenId: string; token?: string }> {
    if (real) return invoke("agents_set", rule);
    const named = rule.hosts.map((h) => ({ ...h, label: h.hostId, team: null }));
    const snippets = rule.snippets ?? [];
    const snippetNames = snippets.flatMap((r) => (r.type === "one" ? [{ vaultId: r.vaultId, id: r.id, name: r.id, team: null }] : []));
    if (rule.id) {
      demoTokens = demoTokens.map((t) => (t.id === rule.id ? { ...t, reach: rule.reach, named, scopes: rule.scopes, ...(rule.snippets ? { snippets, snippetNames } : {}) } : t));
      return Promise.resolve({ tokenId: rule.id });
    }
    const id = `t${demoTokens.length + 1}`;
    demoTokens = [...demoTokens, { id, agent: rule.agent ?? "", hosts: named, named, reach: rule.reach, scopes: rule.scopes, snippets, snippetNames, createdAt: Date.now(), expiresAt: null, expired: false, lastUsed: null }];
    return Promise.resolve({ tokenId: id, token: "dtr_demo" });
  },

  /** Writes an error of the window into the log (the core's file: the window can't write one). */
  logWrite(level: "error" | "warn" | "info", message: string): Promise<void> {
    return real ? invoke("log_write", { level, message }) : Promise.resolve();
  },

  /** What failed in the window's webview before this page loaded (once): it was loaded or started again. */
  windowFailure(): Promise<{ process: string; reason?: string; exitCode?: string; module?: string } | null> {
    return real ? invoke("window_failure") : Promise.resolve(null);
  },

  /** The end of the log, and where it is. */
  logTail(bytes = 64 * 1024): Promise<{ path: string; dir: string; text: string }> {
    return real ? invoke("log_tail", { bytes }) : Promise.resolve({ path: "", dir: "", text: "" });
  },

  /** Puts an agent's token into an AI client's config of Detour's MCP server: it starts with the access. */
  mcpClientToken(id: string, token: string): Promise<void> {
    return real ? invoke("mcp_client_token", { id, token }) : Promise.resolve();
  },

  /** What an agent ran in a session, for its tab. */
  sessionRuns(sessionId: string): Promise<AgentRun[]> {
    return real ? invoke("session_runs", { sessionId }) : Promise.resolve([]);
  },

  /** AI clients on this computer, to add Detour to (none when the command line isn't installed). */
  mcpClients(): Promise<McpClient[]> {
    return real ? invoke("mcp_clients") : Promise.resolve(demoClients);
  },

  mcpClientSet(id: string, on: boolean): Promise<void> {
    return invoke("mcp_client_set", { id, on });
  },

  /**
   * What the tray says, whether closing the window hides it there (`keep`), and what its close
   * button does: as `keep` says, quits, or asks first (`onCloseRequested`).
   */
  traySet(texts: { tooltip: string; status: string; open: string; lock: string | null; quit: string; keep: boolean; close: "hide" | "quit" | "ask" }): Promise<void> {
    return real ? invoke("tray_set", { texts }) : Promise.resolve();
  },

  /** The close button was pressed while closing would end sessions or tunnels. Returns how to stop listening. */
  onCloseRequested(cb: () => void): () => void {
    if (!real) return () => {};
    const stop = listen("close-requested", () => cb());
    return () => void stop.then((f) => f());
  },

  /** Ends the core (its sessions and tunnels) and the app. */
  appQuit(): Promise<void> {
    return real ? invoke("app_quit") : Promise.resolve();
  },

  /** Whether `detour` can be put on the PATH from the app (macOS), and is. */
  cliStatus(): Promise<{ canInstall: boolean; installed: boolean }> {
    return real ? invoke("cli_status") : Promise.resolve({ canInstall: false, installed: false });
  },

  /** Puts `detour` on the PATH (macOS asks for the administrator password). */
  cliInstall(): Promise<void> {
    return invoke("cli_install");
  },

  /** Shows the window (from the tray) and asks for the person's attention: someone waits for an answer in it. */
  windowAttention(): Promise<void> {
    return real ? invoke("window_attention") : Promise.resolve();
  },

  /** Takes a token away: its sessions, file browsers and tunnels close. */
  agentsRevoke(id: string): Promise<boolean> {
    if (!real) {
      demoTokens = demoTokens.filter((t) => t.id !== id);
      return Promise.resolve(true);
    }
    return invoke("agents_revoke", { id });
  },

  /** Someone is using the window: auto-lock counts from now. */
  activity(): Promise<void> {
    return real ? invoke("activity") : Promise.resolve();
  },

  sessionInput(sessionId: string, data: string) {
    return invoke("session_input", { sessionId, data });
  },

  sessionResize(sessionId: string, cols: number, rows: number) {
    return invoke("session_resize", { sessionId, cols, rows });
  },

  /** Writes what a session shows from now on to a file (`path` from pickOutputPath); null ends it. The window hears `session.recording`. */
  sessionRecord(sessionId: string, path: string | null): Promise<void> {
    return invoke("session_record", { sessionId, path });
  },

  sessionClose(sessionId: string) {
    return invoke("session_close", { sessionId });
  },

  /* teams (detour-core only) */

  myId: (): Promise<MyId> => invoke("my_id"),
  idInspect: (detourId: string): Promise<string> => invoke("id_inspect", { detourId }),
  recoveryKeyNew: (): Promise<string> => invoke("recovery_key_new"),
  teamsList: (): Promise<TeamEntry[]> => invoke("teams_list"),
  teamCreate: (path: string, name: string, myName: string, recoveryKey: string): Promise<TeamView> => invoke("team_create", { path, name, myName, recoveryKey }),
  teamInspect: (path: string): Promise<VaultInfo> => invoke("team_inspect", { path }),
  teamJoin: (path: string, root: string): Promise<TeamView> => invoke("team_join", { path, root }),
  teamRecover: (path: string, recoveryKey: string, myName: string): Promise<TeamView> => invoke("team_recover", { path, recoveryKey, myName }),
  teamLeave: (id: string): Promise<void> => invoke("team_leave", { id }),
  teamSync: (id: string, trustFingerprint?: string): Promise<TeamView> => invoke("team_sync", { id, trustFingerprint: trustFingerprint ?? null }),
  teamCreateGit: (g: GitLogin, name: string, myName: string, recoveryKey: string, trustFingerprint?: string): Promise<TeamView> =>
    invoke("team_create_git", { url: g.url, auth: g.auth, token: g.token ?? null, github: g.github ?? false, name, myName, recoveryKey, trustFingerprint: trustFingerprint ?? null }),
  /** Clones a repository to see whose team it is; `token` hands the clone to teamJoinGit. */
  teamInspectGit: (g: GitLogin, trustFingerprint?: string): Promise<{ info: VaultInfo; clone: string }> =>
    invoke("team_inspect_git", { url: g.url, auth: g.auth, token: g.token ?? null, github: g.github ?? false, trustFingerprint: trustFingerprint ?? null }),
  /** Trusts a repository server's new key in place of the pinned one. */
  teamReplaceServerKey: (id: string, fingerprint: string): Promise<TeamView> => invoke("team_replace_server_key", { id, fingerprint }),
  teamJoinGit: (clone: string, root: string, g: GitLogin): Promise<TeamView> => invoke("team_join_git", { clone, root, url: g.url, auth: g.auth, token: g.token ?? null, github: g.github ?? false }),
  /** Replaces the HTTPS token of a team's repository. */
  teamSetGitToken: (id: string, token: string): Promise<TeamView> => invoke("team_set_git_token", { id, token }),
  /** From now on reaches a team's repository with this device's GitHub sign-in. */
  teamUseGithub: (id: string): Promise<TeamView> => invoke("team_use_github", { id }),
  teamRecoverGit: (g: GitLogin, recoveryKey: string, myName: string, trustFingerprint?: string): Promise<TeamView> =>
    invoke("team_recover_git", { url: g.url, auth: g.auth, token: g.token ?? null, github: g.github ?? false, recoveryKey, myName, trustFingerprint: trustFingerprint ?? null }),
  teamCreateDrive: (drive: DriveFolderRef, name: string, myName: string, recoveryKey: string): Promise<TeamView> => invoke("team_create_drive", { drive, name, myName, recoveryKey }),
  teamInspectDrive: (drive: DriveFolderRef): Promise<{ info: VaultInfo; clone: string }> => invoke("team_inspect_drive", { drive }),
  teamJoinDrive: (clone: string, root: string, drive: DriveFolderRef): Promise<TeamView> => invoke("team_join_drive", { clone, root, drive }),
  teamRecoverDrive: (drive: DriveFolderRef, recoveryKey: string, myName: string): Promise<TeamView> => invoke("team_recover_drive", { drive, recoveryKey, myName }),
  teamPut: (id: string, data: PersonalData, base?: PersonalData): Promise<TeamView> => invoke("team_put", { id, update: toView(data), base: base ? toView(base) : null }),
  teamRename: (id: string, name: string): Promise<TeamView> => invoke("team_rename", { id, name }),
  teamMemberAdd: (id: string, detourId: string, name: string, role: Role, access: Level): Promise<TeamView> => invoke("team_member_add", { id, detourId, name, role, access }),
  teamMemberUpdate: (id: string, member: string, role: Role): Promise<TeamView> => invoke("team_member_update", { id, member, role }),
  teamAccessSet: (id: string, changes: { record: string; member: string; level: Level }[]): Promise<TeamView> => invoke("team_access_set", { id, changes }),
  /** Sets or (with null) removes your own login for a team host. */
  teamOwnLoginSet: (id: string, hostId: string, login: Omit<OwnLogin, "hasPassword"> | null): Promise<TeamView> => invoke("team_own_login_set", { id, hostId, login }),
  teamMemberRemove: (id: string, member: string): Promise<TeamView> => invoke("team_member_remove", { id, member }),
  teamResolveField: (id: string, coll: string, record: string, field: string, pick: number): Promise<TeamView> => invoke("team_resolve_field", { id, coll, record, field, pick }),
  teamResolveDeleted: (id: string, coll: string, record: string, keep: boolean): Promise<TeamView> => invoke("team_resolve_deleted", { id, coll, record, keep }),
  teamLog: (id: string): Promise<TeamLogEntry[]> => invoke("team_log", { id }),
  teamHistory: (id: string, record: string): Promise<TeamLogEntry[]> => invoke("team_history", { id, record }),
  teamDeleted: (id: string): Promise<DeletedRecord[]> => invoke("team_deleted", { id }),
  teamRollbackPlan: (id: string, to: Rollback): Promise<{ items: RollbackItem[] }> => invoke("team_rollback_plan", { id, to }),
  teamRollback: (id: string, to: Rollback): Promise<{ view: TeamView; done: { applied: number; skipped: number; entry: string | null } }> => invoke("team_rollback", { id, to }),

  /** The system's package manager updates this copy (an AUR package), so Detour can't install a new version itself. */
  updatedBySystem: (): Promise<boolean> => invoke("updated_by_system"),

  /** Opens a web link from a terminal in the browser, once the person said so: http and https only. */
  async openWebLink(url: string): Promise<void> {
    if (real) return invoke("open_web_link", { url });
    window.open(url, "_blank", "noopener");
  },

  /** Native folder picker; null if cancelled or not in the app window. */
  /** Opens a page in the system browser (only the sites in the capabilities: GitHub, the drives' sign-ins, Ko-fi). */
  async openInBrowser(url: string): Promise<void> {
    if (real) return openUrl(url);
    if (url.includes("/installations/")) demoGithub.installed = true;
    window.open(url, "_blank", "noopener");
  },

  async pickFolder(): Promise<string | null> {
    if (!real) return null;
    const r = await open({ directory: true, multiple: false });
    return typeof r === "string" ? r : null;
  },

  /* tunnels (detour-core only) */

  /** Opens a tunnel; `secret` and `trustFingerprint` answer a login's prompts. */
  tunnelStart: (t: Tunnel, secret: string | null, trustFingerprint: string | null): Promise<void> =>
    invoke("tunnel_start", { vaultId: t.vaultId, tunnelId: t.id, secret, trustFingerprint }),
  tunnelStop: (t: Tunnel): Promise<void> => invoke("tunnel_stop", { vaultId: t.vaultId, tunnelId: t.id }),
  /** Running and failed tunnels, keyed `<vault>/<tunnel>`. */
  tunnelsStatus: (): Promise<{ key: string; state: "on" | "error"; connections: number; error: CoreError | null }[]> => invoke("tunnels_status"),

  /* proxies (detour-core only) */

  /** This person's own grouping of a team's hosts; null drops it. */
  layoutSet: (teamId: string, layout: Layout | null): Promise<TeamView> => invoke("layout_set", { id: teamId, layout }),
  /** This person's own settings of groups. */
  groupPrefs: (): Promise<GroupPrefs[]> => (real ? invoke("group_prefs") : Promise.resolve([])),
  /** Sets (or with `drop` removes) this person's settings of a group; all of them back. */
  groupPrefsSet: (prefs: GroupPrefs, drop = false): Promise<GroupPrefs[]> => invoke("group_prefs_set", { prefs, drop }),

  /** Tries a proxy as edited (typed secrets, else the saved ones): milliseconds to reach something through it. */
  proxyCheck: ({ vaultId, access: _a, ...proxy }: SavedProxy): Promise<{ ms: number }> => invoke("proxy_check", { vaultId, proxy }),
  /** A proxy from a `vless://` link or a WireGuard config, with its secrets. */
  async proxyParse(text: string): Promise<ParsedProxy> {
    if (real) return invoke("proxy_parse", { text });
    // The demo reads one example link.
    if (!/^\s*vless:\/\//i.test(text) && !/\[Interface\]/i.test(text)) throw { kind: "proxy", reason: "protocol" } satisfies CoreError;
    return {
      name: "Frankfurt",
      kind: { type: "vless", address: "de.example.net", port: 443, security: "reality", sni: "www.microsoft.com", alpn: [], publicKey: "Z84J2IelR9ch3k8VtlVhhs5ycBUlXA7wHBWcBrjqnAw", shortId: "6ba85179e30d4fc2", pinnedCert: "", transport: "tcp", flow: "xtls-rprx-vision", path: "", host: "", mode: "", extra: "", params: { fp: "chrome" } },
      secrets: { uuid: "b831381d-6324-4d53-ad4f-8cda48b30811" },
    };
  },
  /** A proxy as a `vless://` link or a WireGuard config, secrets included. */
  proxyExport: (p: SavedProxy): Promise<{ text: string }> => (real ? invoke("proxy_export", { vaultId: p.vaultId, proxyId: p.id }) : Promise.resolve({ text: `${p.kind.type}://demo` })),

  /* clipboard: the system one in the app, the browser's in the demo */

  async clipboardRead(): Promise<string> {
    try {
      return real ? await readText() : await navigator.clipboard.readText();
    } catch {
      return "";
    }
  },
  async clipboardWrite(text: string): Promise<boolean> {
    try {
      if (real) await writeText(text);
      else await navigator.clipboard.writeText(text);
      return true;
    } catch {
      return false;
    }
  },

  /* teams on this person's other devices */

  teamsPending: (): Promise<PendingTeam[]> => (real ? invoke("teams_pending") : Promise.resolve([])),
  teamJoinLinked: (teamId: string, path: string): Promise<TeamView> => invoke("team_join_linked", { teamId, path }),
  /** Joins here, through a drive folder, a team another device keeps in a folder its drive app syncs. */
  teamJoinLinkedDrive: (teamId: string, drive: DriveFolderRef): Promise<TeamView> => invoke("team_join_linked_drive", { teamId, drive }),

  /* moving over from OpenSSH (into the personal vault) */

  sshImportPreview: (vaultId: string): Promise<ImportPreview> => invoke("ssh_import_preview", { vaultId }),
  sshImport: (aliases: string[], knownHosts: boolean, vaultId: string): Promise<{ hosts: number; keys: number; known: number }> => invoke("ssh_import", { aliases, knownHosts, vaultId }),
  /** Hosts another client keeps: at `path` (a file or folder), or where the client keeps them. */
  foreignPreview: (client: ForeignClient, path: string | null, vaultId: string): Promise<{ source: string; hosts: ForeignHost[] }> => invoke("foreign_preview", { client, path, vaultId }),
  foreignImport: (client: ForeignClient, path: string | null, keys: string[], vaultId: string): Promise<{ hosts: number; keys: number; tunnels: number }> => invoke("foreign_import", { client, path, keys, vaultId }),
  /** A file or folder to import from; null when the person backed out. */
  async pickImportSource(folder: boolean, extensions?: string[]): Promise<string | null> {
    if (!real) return folder ? "Sessions" : "hosts.csv";
    const r = await open({ multiple: false, directory: folder, filters: extensions && !folder ? [{ name: extensions.join(", "), extensions }] : undefined });
    return typeof r === "string" ? r : null;
  },

  /* personal vault sync */

  syncStatus: (): Promise<SyncInfo> => (real ? invoke("sync_status") : demoSync.status()),
  /** Syncs now; `changed` means the personal vault should be read again. */
  syncNow: (trustFingerprint?: string): Promise<{ changed: boolean; status: SyncInfo }> =>
    real ? invoke("sync_now", { trustFingerprint: trustFingerprint ?? null }) : demoSync.now(),
  syncEnable: (place: SyncPlace, trustFingerprint?: string): Promise<SyncInfo> => {
    if (!real) return demoSync.enable(place);
    if ("path" in place) return invoke("sync_enable_folder", { path: place.path });
    if ("drive" in place) return invoke("sync_enable_drive", { drive: place.drive });
    return invoke("sync_enable_git", { url: place.url, auth: place.auth, token: place.token ?? null, github: place.github ?? false, trustFingerprint: trustFingerprint ?? null });
  },
  /** Joins the vault this person syncs on other devices, with a pairing code or the recovery key.
   *  `merge`: the person agreed to add this device's own hosts and keys to it (asked on `syncHasRecords`). */
  syncJoin: (place: SyncPlace, code: string, merge: boolean, trustFingerprint?: string): Promise<SyncInfo> => {
    if (!real) return demoSync.join(place, code, merge);
    if ("path" in place) return invoke("sync_join_folder", { path: place.path, code, merge });
    if ("drive" in place) return invoke("sync_join_drive", { drive: place.drive, code, merge });
    return invoke("sync_join_git", { url: place.url, auth: place.auth, token: place.token ?? null, github: place.github ?? false, code, merge, trustFingerprint: trustFingerprint ?? null });
  },
  /** Deletes here what the last sync held back (`syncDeletes`), then syncs. */
  syncAllowDeletions: (): Promise<{ changed: boolean; status: SyncInfo }> => (real ? invoke("sync_allow_deletions") : demoSync.now()),
  syncAddDevice: (): Promise<Pairing> => (real ? invoke("sync_add_device") : demoSync.addDevice()),
  syncRecoveryKey: (): Promise<string> => (real ? invoke("sync_recovery_key") : demoSync.recoveryKey()),
  syncDisable: (): Promise<void> => (real ? invoke("sync_disable") : demoSync.disable()),
  syncReplaceServerKey: (fingerprint: string): Promise<{ changed: boolean; status: SyncInfo }> => invoke("sync_replace_server_key", { fingerprint }),
  syncSetToken: (token: string): Promise<{ changed: boolean; status: SyncInfo }> => invoke("sync_set_token", { token }),
  syncUseGithub: (): Promise<{ changed: boolean; status: SyncInfo }> => invoke("sync_use_github"),

  /* signing in with GitHub (the Detour Sync app, device flow) */

  /** Who this device is signed in to GitHub as. */
  githubUser: async (): Promise<string | null> => (real ? invoke("github_user") : demoGithub.user),
  githubStart: async (): Promise<GithubCode> => {
    if (real) return invoke("github_start");
    demoGithub.polls = 0;
    return { deviceCode: "demo", userCode: "WDJB-MJHT", verificationUri: "https://github.com/login/device", expiresIn: 900, interval: 2 };
  },
  githubPoll: async (deviceCode: string): Promise<GithubPoll> => {
    if (real) return invoke("github_poll", { deviceCode });
    if (++demoGithub.polls < 3) return { status: "pending" };
    demoGithub.user = "inotsleep";
    return { status: "done", user: demoGithub.user };
  },
  /** Whether the sign-in reaches a github.com repository: the app is installed on it. */
  githubRepoAccess: async (url: string): Promise<boolean> => (real ? invoke("github_repo_access", { url }) : demoGithub.installed),
  githubSignOut: async (): Promise<void> => {
    if (real) return invoke("github_sign_out");
    demoGithub.user = null;
  },

  /* cloud drives */

  driveAccounts: async (): Promise<DriveAccount[]> => (real ? invoke("drive_accounts") : demoDrive.accounts),
  driveSignIn: async (provider: DriveProvider): Promise<DriveStart> => {
    if (real) return invoke("drive_sign_in", { provider });
    demoDrive.polls = 0;
    return provider === "onedrive"
      ? { kind: "device", userCode: "F7KQ-2XMP", verificationUri: "https://microsoft.com/devicelogin", interval: 2 }
      : { kind: "browser", url: provider === "gdrive" ? "https://accounts.google.com/o/oauth2/v2/auth" : "https://www.dropbox.com/oauth2/authorize", paste: false };
  },
  driveSignInPoll: async (provider: DriveProvider): Promise<DrivePoll> => {
    if (real) return invoke("drive_sign_in_poll", { provider });
    if (++demoDrive.polls < 3) return { status: "pending" };
    const account = provider === "onedrive" ? "me@outlook.com" : provider === "gdrive" ? "me@gmail.com" : "me@example.com";
    demoDrive.accounts = [...demoDrive.accounts.filter((a) => a.provider !== provider || a.account !== account), { provider, account, signedIn: true }];
    return { status: "done", account };
  },
  driveSignInCode: (provider: DriveProvider, code: string): Promise<string> => invoke("drive_sign_in_code", { provider, code }),
  /** Signs out of one account of a drive (all of them without `account`). */
  driveSignOut: async (provider: DriveProvider, account?: string): Promise<void> => {
    if (real) return invoke("drive_sign_out", { provider, account: account ?? null });
    demoDrive.accounts = demoDrive.accounts.filter((a) => a.provider !== provider || (account !== undefined && a.account !== account));
  },
  /** The folders in a folder (null: the drive's top, with what is shared with this person). */
  driveBrowse: async (provider: DriveProvider, folder: DriveFolderRef | null, account: string | null): Promise<DriveListing> => {
    if (real) return invoke("drive_browse", { provider, folder, account });
    const path = folder?.label ?? "";
    const names = demoDrive.folders[path] ?? [];
    const here = folder ?? { provider, id: "root", label: "", account };
    const shared = path === "" ? [{ id: "shared-acme", name: "Acme Ops", shared: true }] : [];
    return { folder: here, folders: [...names.map((n) => ({ id: `${path}/${n}`, name: n, shared: false })), ...shared] };
  },
  driveFolderCreate: async (provider: DriveProvider, parent: DriveFolderRef | null, name: string, account: string | null): Promise<DriveFolderRef> => {
    if (real) return invoke("drive_folder_create", { provider, parent, name, account });
    const path = parent?.label ?? "";
    demoDrive.folders[path] = [...(demoDrive.folders[path] ?? []), name];
    return { provider, id: `${path}/${name}`, label: path ? `${path}/${name}` : name, account };
  },
  /** The folder a share link points to; the drive is told by the link. */
  driveLink: async (url: string, provider: DriveProvider | undefined, account: string | null): Promise<DriveFolderRef> => {
    if (real) return invoke("drive_link", { url, provider: provider ?? null, account });
    return { provider: provider ?? "onedrive", id: "linked", label: "Team", link: url, account };
  },

  /* files (SFTP) */

  /** Opens a file browser on a host; `secret` and `trustFingerprint` answer a login's prompts. */
  async filesOpen(host: Host, secret: string | null, trustFingerprint: string | null): Promise<{ id: string; home: string }> {
    if (api.usesCore(host.vaultId)) return invoke("files_open", { vaultId: host.vaultId, hostId: host.id, secret, trustFingerprint });
    await demoDelay(500);
    if (host.online === false) throw { kind: "unreachable", endpoint: `${host.address}:${host.port}` } satisfies CoreError;
    demoUsers.set(host.id, host.user);
    return { id: host.id, home: mockFiles.home(host.user) };
  },
  async filesList(id: string, path: string): Promise<FileEntry[]> {
    if (real) return invoke("files_list", { id, path });
    await demoDelay(120);
    return mockFiles.list(demoUser(id), path);
  },
  async filesResolve(id: string, path: string): Promise<string> {
    return real ? invoke("files_resolve", { id, path }) : mockFiles.resolve(path);
  },
  async filesMkdir(id: string, path: string): Promise<void> {
    if (real) return invoke("files_mkdir", { id, path });
    mockFiles.mkdir(demoUser(id), path);
  },
  async filesRename(id: string, from: string, to: string): Promise<void> {
    if (real) return invoke("files_rename", { id, from, to });
    mockFiles.rename(demoUser(id), from, to);
  },
  /** Removes a file, or a folder with everything in it. */
  /** Removes a file or a folder with everything in it; `onProgress` counts its files and folders. */
  async filesRemove(id: string, path: string, transfer: string, onProgress: OnProgress): Promise<void> {
    if (real) return invoke("files_remove", { id, path, transfer, onProgress: progressChannel(onProgress) });
    await demoTransfer(transfer, 40, onProgress);
    mockFiles.remove(demoUser(id), path);
  },
  /** Downloads a file to the place the user picked. */
  async filesDownload(id: string, remote: string, local: string, transfer: string, onProgress: OnProgress): Promise<void> {
    if (real) {
      await invoke("files_download", { id, remote, local, transfer, onProgress: progressChannel(onProgress) });
      return invoke("mark_downloaded", { path: local });
    }
    await demoTransfer(transfer, mockFiles.size(demoUser(id), remote), onProgress);
  },
  /** Downloads a file or a whole folder (`atOnce` of its files at a time) into a local folder, under a name not taken there. Returns where it went. */
  async filesDownloadInto(id: string, remote: string, localDir: string, atOnce: number, transfer: string, onProgress: OnProgress): Promise<string> {
    if (real) {
      const path = await invoke<string>("files_download_into", { id, remote, localDir, atOnce, transfer, onProgress: progressChannel(onProgress) });
      await invoke("mark_downloaded", { path });
      return path;
    }
    const size = mockFiles.size(demoUser(id), remote);
    await demoTransfer(transfer, size, onProgress);
    return mockLocal.add(localDir, baseName(remote), size);
  },
  /** Uploads a file or a whole folder (`atOnce` of its files at a time); with `replace` what is there is replaced once the upload is complete. */
  async filesUpload(id: string, local: LocalFile, remote: string, replace: boolean, atOnce: number, transfer: string, onProgress: OnProgress): Promise<void> {
    if (real) return invoke("files_upload", { id, local: local.path, remote, replace, atOnce, transfer, onProgress: progressChannel(onProgress) });
    const size = demoPicked.get(local.path) ?? mockLocal.size(local.path);
    await demoTransfer(transfer, size, onProgress);
    mockFiles.upload(demoUser(id), remote, size);
  },
  /** Sets Unix permission bits (`0o755`). */
  async filesChmod(id: string, path: string, mode: number): Promise<void> {
    if (real) return invoke("files_chmod", { id, path, mode });
    mockFiles.chmod(demoUser(id), path, mode);
  },
  async filesCancel(transfer: string): Promise<void> {
    if (real) return invoke("files_cancel", { transfer });
    demoCancelled.add(transfer);
  },
  async filesClose(id: string): Promise<void> {
    if (real) await invoke("files_close", { id });
  },

  /* this computer's files, beside a server's */

  async localHome(): Promise<string> {
    return real ? invoke("local_home") : mockLocal.home;
  },
  /** A folder on this computer; "" lists the drives. */
  async localList(path: string): Promise<FileEntry[]> {
    if (real) return invoke("local_list", { path });
    await demoDelay(80);
    return mockLocal.list(path);
  },
  async localMkdir(path: string): Promise<void> {
    if (real) return invoke("local_mkdir", { path });
    mockLocal.mkdir(path);
  },
  /** Moves files and folders on this computer to the system's trash. */
  async localTrash(paths: string[]): Promise<void> {
    if (real) return invoke("local_trash", { paths });
    paths.forEach((p) => mockLocal.remove(p));
  },
  /** Opens a file on this computer with the app the system uses for it. */
  async openLocal(path: string): Promise<void> {
    if (real) return invoke("open_local", { path });
  },
  /** Editors installed on this computer. */
  /** Fonts of this computer whose characters are all as wide, by name. */
  async terminalFonts(): Promise<string[]> {
    return real ? invoke("terminal_fonts") : ["Cascadia Mono", "Consolas", "Courier New", "Fira Code", "JetBrains Mono"];
  },

  async editors(): Promise<Editor[]> {
    if (real) return invoke("editors");
    return [
      { name: "VS Code", path: String.raw`C:\Users\demo\AppData\Local\Programs\Microsoft VS Code\Code.exe` },
      { name: "Notepad++", path: String.raw`C:\Program Files\Notepad++\notepad++.exe` },
      { name: "Notepad", path: String.raw`C:\Windows\System32\notepad.exe` },
    ];
  },
  /** Opens a file on this computer in a given program. */
  async openWith(path: string, program: string): Promise<void> {
    if (real) return invoke("open_with", { path, program });
  },
  /** Asks for a program to edit files with; null if cancelled. */
  async pickProgram(): Promise<Editor | null> {
    if (!real) return null;
    const r = await open({ multiple: false, directory: false, filters: navigator.userAgent.includes("Windows") ? [{ name: "Programs", extensions: ["exe", "cmd", "bat"] }] : undefined });
    if (typeof r !== "string") return null;
    return { name: baseName(r).replace(/\.(exe|cmd|bat|app)$/i, ""), path: r };
  },
  /** Where the copy of a server's file being edited goes. */
  async editCopyPath(name: string): Promise<string> {
    return real ? invoke("edit_copy_path", { name }) : `C:\\Temp\\detour-edit\\${name}`;
  },
  /** When a copy being edited last changed; null once it is gone or no longer a plain file in its place. */
  async editCopyModified(path: string): Promise<number | null> {
    return real ? invoke("edit_copy_modified", { path }) : path ? 1 : null;
  },
  /** Removes a copy that is done with. */
  async editCopyDone(path: string): Promise<void> {
    if (real) await invoke("edit_copy_done", { path });
  },

  /** Asks which files to upload; empty if cancelled. */
  async pickUploads(): Promise<LocalFile[]> {
    if (real) {
      const r = await open({ multiple: true, directory: false });
      return (r ?? []).map((path) => ({ path, name: baseName(path) }));
    }
    return new Promise((resolve) => {
      const input = Object.assign(document.createElement("input"), { type: "file", multiple: true });
      input.onchange = () => resolve(demoLocal([...(input.files ?? [])]));
      input.oncancel = () => resolve([]);
      input.click();
    });
  },

  /** Asks which folders to upload; empty if cancelled. Only in the app. */
  async pickUploadFolders(): Promise<LocalFile[]> {
    if (!real) return [];
    const r = await open({ multiple: true, directory: true });
    return (r ?? []).map((path) => ({ path, name: baseName(path) }));
  },

  /** Files dropped from a browser drag (the demo); in the app drops come from onFileDrop. */
  droppedFiles: (list: FileList): LocalFile[] => demoLocal([...list]),

  /** Asks where to save a download; null if cancelled. */
  async pickDownloadTarget(name: string): Promise<string | null> {
    // A server's name as one plain name that shows as what it is (a right-to-left mark can make
    // `txt.exe` read as `exe.txt`, and a separator would start the dialog in another folder).
    if (real) return save({ defaultPath: await invoke<string>("plain_name", { name }) });
    return name;
  },

  /** Asks where to save a terminal's output; null if cancelled. A team names its hosts, so the name is made plain. */
  pickOutputPath: (name: string): Promise<string | null> => api.pickDownloadTarget(name),

  /** Asks for a folder to download several things into; null if cancelled. */
  async pickDownloadFolder(): Promise<string | null> {
    if (real) {
      const r = await open({ directory: true, multiple: false });
      return typeof r === "string" ? r : null;
    }
    return tr().demo.downloads;
  },

  /** Files dragged onto the window from the system, in the app. Returns how to stop listening. */
  async onFileDrop(cb: (e: { type: "enter" | "over" | "leave" } | { type: "drop"; files: LocalFile[] }) => void): Promise<() => void> {
    if (!real) return () => {};
    return getCurrentWebview().onDragDropEvent(({ payload: p }) => {
      if (p.type === "drop") cb({ type: "drop", files: p.paths.map((path) => ({ path, name: baseName(path) })) });
      else cb({ type: p.type });
    });
  },

  async secretSave(host: Host, kind: SecretKind, value: string): Promise<void> {
    if (api.usesCore(host.vaultId)) return invoke("secret_save", { vaultId: host.vaultId, hostId: host.id, kind, value });
    if (kind === "password") mockSecrets.hostPasswords.set(host.id, value);
    else if (host.auth.type === "key") mockSecrets.keyPassphrases.set(host.auth.keyId, value);
  },
};
