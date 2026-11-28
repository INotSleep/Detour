import { Fragment, isValidElement, memo, startTransition, useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import {
  AppWindow, ArrowDown, ArrowUp, Check, ChevronDown, ChevronUp, Copy, Download, Ellipsis, File, FilePen, FileSymlink, FolderOpen, FolderPlus, Folder, House, KeyRound, Link2, Loader2, Pencil, RotateCw, Server, ShieldAlert, ShieldQuestion, SquareTerminal, Trash2, Upload, UserCog, X,
} from "lucide-react";
import { PanelLeftOpen, type LucideIcon } from "lucide-react";
import { api, errorText, isCoreError, trustMore, type Editor, type FileEntry, type FileNames, type LocalFile, type SecretKind } from "../lib/api";
import { hit, keysOf } from "../lib/shortcuts";
import { copyText, uid, useStore } from "../lib/store";
import { locale, tr, useT } from "../i18n";
import type { Host } from "../lib/types";
import { loginUser } from "../lib/groups";
import type { SessionStatus } from "../lib/fakeShell";
import { Button, Checkbox, ConfirmDialog, ContextMenu, Field, IconButton, Menu, Modal, PasswordInput, type MenuItem } from "./ui";
import { HostChooser, LocalPane, lastPart } from "./LocalFiles";
import { EditorChooser, openIn } from "./Editors";

interface Props {
  /** Null until a host is chosen for a new SFTP tab. */
  host: Host | null;
  /** In a pane of a split tab, where this computer's side is hidden unless shown. */
  inPane?: boolean;
  active: boolean;
  onStatus: (s: SessionStatus) => void;
  onClose: () => void;
  onPickHost: (hostId: string) => void;
}

/** What this computer's side can ask of the server's side. */
interface RemoteHandle {
  upload: (items: LocalFile[]) => void;
  download: (items: FileEntry[]) => void;
}

/** Rows dragged from one side; `drop` runs when they land on the other. */
export type StartDrag = (ev: React.MouseEvent, label: string, drop: () => void) => void;

type Side = "local" | "remote";
/** The other side under the pointer, when it takes the drop. */
type Over = { side: Side; rect: DOMRect; label: string } | null;
interface Layer {
  show: (d: { from: Side; label: string; x: number; y: number } | null) => void;
  over: (o: Over) => void;
  move: (x: number, y: number) => void;
}

/**
 * Dragging rows between the two sides, with the pointer: the webview's own
 * drag and drop is taken by drops from the system. Only the drag layer
 * redraws while the pointer moves; the lists don't.
 */
function usePaneDrag(accepts: (to: Side) => string | null) {
  const layer = useRef<Layer | null>(null);
  const acceptsRef = useRef(accepts);
  acceptsRef.current = accepts;

  const start = (from: Side): StartDrag => (ev, label, drop) => {
    if (ev.button !== 0 || (ev.target as HTMLElement).closest("button, input")) return;
    const x0 = ev.clientX;
    const y0 = ev.clientY;
    let dragging = false;
    let over: Over = null;
    let frame = 0;
    let last = { x: x0, y: y0 };
    // The other side of this tab, measured once: hit tests by coordinates cost nothing per move.
    const other = (ev.currentTarget as HTMLElement).closest(".files")?.querySelector<HTMLElement>(`.files-pane.${from === "local" ? "remote" : "local"}`);
    const rect = other?.getBoundingClientRect();
    const to: Side = from === "local" ? "remote" : "local";
    const sideAt = (x: number, y: number): Over => {
      if (!rect || x < rect.left || x > rect.right || y < rect.top || y > rect.bottom) return null;
      const into = acceptsRef.current(to);
      return into === null ? null : { side: to, rect, label: into };
    };
    const paint = () => {
      frame = 0;
      layer.current?.move(last.x, last.y);
      const now = sideAt(last.x, last.y);
      if (now?.side !== over?.side || now?.label !== over?.label) layer.current?.over(now);
      over = now;
    };
    const move = (e: MouseEvent) => {
      e.preventDefault();
      last = { x: e.clientX, y: e.clientY };
      if (!dragging) {
        if (Math.hypot(e.clientX - x0, e.clientY - y0) < 6) return;
        dragging = true;
        layer.current?.show({ from, label, x: e.clientX, y: e.clientY });
      }
      if (!frame) frame = requestAnimationFrame(paint);
    };
    const up = (e: MouseEvent) => {
      window.removeEventListener("mousemove", move);
      window.removeEventListener("mouseup", up);
      cancelAnimationFrame(frame);
      if (dragging) {
        layer.current?.show(null);
        if (sideAt(e.clientX, e.clientY)) drop();
      }
    };
    window.addEventListener("mousemove", move);
    window.addEventListener("mouseup", up);
  };

  return { start, view: <DragLayer handle={layer} /> };
}

function DragLayer({ handle }: { handle: React.MutableRefObject<Layer | null> }) {
  const [drag, setDrag] = useState<{ from: Side; label: string; x: number; y: number } | null>(null);
  const [over, setOver] = useState<Over>(null);
  const ghost = useRef<HTMLDivElement>(null);
  handle.current = {
    show: (d) => {
      setDrag(d);
      setOver(null);
    },
    over: setOver,
    move: (x, y) => {
      if (ghost.current) ghost.current.style.transform = `translate(${x + 14}px, ${y + 14}px)`;
    },
  };
  if (!drag) return null;
  return (
    <>
      {/* Takes the pointer while dragging, so nothing below reacts to it or has to be restyled. */}
      <div className="files-drag-capture" />
      {over && (
        <div className="files-drop-zone" style={{ top: over.rect.top + 6, left: over.rect.left + 6, width: over.rect.width - 12, height: over.rect.height - 12 }}>
          {over.side === "remote" ? <Upload size={22} /> : <Download size={22} />}
          <span>{over.label}</span>
        </div>
      )}
      <div className="files-drag-ghost" ref={ghost} style={{ transform: `translate(${drag.x + 14}px, ${drag.y + 14}px)` }}>
        {drag.from === "local" ? <Upload size={13} /> : <Download size={13} />}
        <span>{drag.label}</span>
      </div>
    </>
  );
}

interface RemoteProps {
  host: Host;
  active: boolean;
  onStatus: (s: SessionStatus) => void;
  onClose: () => void;
  /** The folder on this computer that downloads go to. */
  localDir: string | null;
  onDownloaded: () => void;
  /** The server's folder once it shows, null before. */
  onFolder: (path: string | null) => void;
  handle: React.MutableRefObject<RemoteHandle | null>;
  onDragRows: StartDrag;
  /** Set while this computer's side is hidden: brings it back. */
  onShowLocal?: () => void;
}

/** Where opening the browser stands. */
type Phase =
  | { kind: "connecting" }
  | { kind: "secret"; secret: SecretKind; trust?: string; error?: string }
  | { kind: "trust"; fingerprint: string; via?: string; trusted?: string }
  | { kind: "changed"; expected: string; actual: string; via?: string; trusted?: string }
  | { kind: "failed"; error: string }
  | { kind: "ready"; id: string; home: string };

interface Transfer {
  id: string;
  /** A removal counts files and folders rather than bytes. */
  kind: "up" | "down" | "remove";
  name: string;
  /** The remote folder it goes to or comes from. */
  dir: string;
  done: number;
  total: number;
  started: number;
  state: "active" | "done" | "error";
  error?: string;
}

export type SortBy = "name" | "size" | "modified";

/** `dir` joined with `name`, in the server's syntax. */
const join = (dir: string, name: string) => (dir.endsWith("/") ? dir + name : `${dir}/${name}`);

function parentOf(path: string) {
  const i = path.replace(/\/+$/, "").lastIndexOf("/");
  return i <= 0 ? "/" : path.slice(0, i);
}

const ROW_HEIGHT = 32;
/**
 * The rows in the page move in blocks of this many, with at least a block beyond the
 * visible ones: scrolling renders anything only every so many rows, and never shows gaps.
 */
const BLOCK = 20;

/** Where the rows of a file list are, and how much of its top the sticky header covers. */
function listGeometry(list: HTMLDivElement | null) {
  const rows = list?.querySelector<HTMLElement>(".files-rows");
  if (!list || !rows) return null;
  return { list, top: rows.offsetTop, head: list.querySelector<HTMLElement>(".files-head")?.offsetHeight ?? 0 };
}

/** Scrolls a file list just enough for row `index` to show below its sticky header. */
export function revealRow(list: HTMLDivElement | null, index: number) {
  const g = listGeometry(list);
  if (!g || index < 0) return;
  const top = g.top + index * ROW_HEIGHT;
  if (top - g.head < g.list.scrollTop) g.list.scrollTop = top - g.head;
  else if (top + ROW_HEIGHT > g.list.scrollTop + g.list.clientHeight) g.list.scrollTop = top + ROW_HEIGHT - g.list.clientHeight;
}

/**
 * The rows of a file list, only those in view and a block around them: a folder of
 * thousands costs no more to lay out, scroll or resize than a short one. The box has
 * the height of all of them, and each row stands at its own place in it, so moving a
 * block adds and drops rows at the edges without shifting (and repainting) the rest.
 * It renders on its own as the list scrolls, without the pane around it; `row` must
 * change only when what the rows show does.
 */
export const WindowedRows = memo(function WindowedRows<T extends object>({ list, items, row }: { list: React.RefObject<HTMLDivElement | null>; items: T[]; row: (item: T) => ReactNode }) {
  const count = items.length;
  const [range, setRange] = useState({ start: 0, end: BLOCK * 4 });
  // A row that stays in view keeps its element, so React passes over it: moving a
  // block makes only the rows that come into view.
  const made = useRef({ row, rows: new WeakMap<T, ReactNode>() });
  if (made.current.row !== row) made.current = { row, rows: new WeakMap() };
  const rowOf = (item: T) => {
    let el = made.current.rows.get(item);
    if (el === undefined) made.current.rows.set(item, (el = row(item)));
    return el;
  };
  useEffect(() => {
    const el = list.current;
    if (!el) return;
    let frame = 0;
    const update = () => {
      frame = 0;
      const g = listGeometry(el);
      if (!g) return;
      const from = el.scrollTop - g.top;
      const first = Math.floor(from / ROW_HEIGHT);
      const last = Math.ceil((from + el.clientHeight) / ROW_HEIGHT);
      const start = Math.max(0, Math.floor((first - BLOCK) / BLOCK) * BLOCK);
      const end = Math.min(count, Math.ceil((last + BLOCK) / BLOCK) * BLOCK);
      // Between frames, in pieces: a block of rows ahead is already there, so a scroll
      // never waits for the next one to be made.
      startTransition(() => setRange((r) => (r.start === start && r.end === end ? r : { start, end })));
    };
    const soon = () => void (frame ||= requestAnimationFrame(update));
    update();
    el.addEventListener("scroll", soon, { passive: true });
    const ro = new ResizeObserver(soon);
    ro.observe(el);
    return () => {
      cancelAnimationFrame(frame);
      el.removeEventListener("scroll", soon);
      ro.disconnect();
    };
  }, [list, count]);
  const start = Math.min(range.start, count);
  const end = Math.min(Math.max(range.end, start), count);
  return (
    <div className="files-rows" style={{ height: count * ROW_HEIGHT }}>
      {items.slice(start, end).map((item, i) => {
        const el = rowOf(item);
        return (
          <div key={(isValidElement(el) && el.key) || start + i} className="files-slot" style={{ top: (start + i) * ROW_HEIGHT }}>
            {el}
          </div>
        );
      })}
    </div>
  );
}) as <T extends object>(props: { list: React.RefObject<HTMLDivElement | null>; items: T[]; row: (item: T) => ReactNode }) => ReactNode;

/** A row's icon; on hover, and on every row while several are selected, a box that adds it to the selection. */
export function RowLead({ icon: Icon, kind, checked, onToggle }: { icon: LucideIcon; kind: string; checked: boolean; onToggle: () => void }) {
  const t = useT().files;
  return (
    <span className="files-lead">
      <Icon size={15} className={`files-icon ${kind}`} />
      <span
        role="checkbox"
        aria-checked={checked}
        aria-label={t.select}
        className={`files-check ${checked ? "on" : ""}`}
        onMouseDown={(ev) => ev.stopPropagation()}
        onDoubleClick={(ev) => ev.stopPropagation()}
        onClick={(ev) => {
          ev.stopPropagation();
          onToggle();
        }}
      >
        {checked && <Check size={11} strokeWidth={3} />}
      </span>
    </span>
  );
}

/**
 * A row's buttons, made the first time the pointer comes over the row (or once it is
 * selected): they show only then anyway, and leaving them out makes a row a third as
 * big, which is what scrolling through a long folder has to lay out and paint.
 */
export function RowActions({ show, children }: { show: boolean; children: ReactNode }) {
  const box = useRef<HTMLSpanElement>(null);
  const [hovered, setHovered] = useState(false);
  useEffect(() => {
    const row = box.current?.closest(".files-row");
    if (!row || hovered) return;
    const enter = () => setHovered(true);
    row.addEventListener("pointerenter", enter);
    return () => row.removeEventListener("pointerenter", enter);
  }, [hovered]);
  return (
    <span ref={box} className="row-actions">
      {(show || hovered) && children}
    </span>
  );
}

// Formatters are slow to make and lists have hundreds of rows: one of each per language.
const formats = new Map<string, Intl.NumberFormat | Intl.DateTimeFormat | Intl.Collator>();
function format<T extends Intl.NumberFormat | Intl.DateTimeFormat | Intl.Collator>(kind: string, make: (lang: string) => T): T {
  const key = `${locale()} ${kind}`;
  let f = formats.get(key);
  if (!f) formats.set(key, (f = make(locale())));
  return f as T;
}

/** "812 B", "8.4 MB", "177 MB", "1.2 GB". */
export function formatBytes(n: number) {
  const units = tr().files.units;
  let i = 0;
  let v = n;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i++;
  }
  const digits = i === 0 || v >= 100 ? 0 : 1;
  const number = format(`bytes${digits}`, (l) => new Intl.NumberFormat(l, { maximumFractionDigits: digits, minimumFractionDigits: digits }));
  return `${number.format(v)} ${units[i]}`;
}

/** "14:32" today, "Oct 21 14:32" this year, "Oct 21, 2024" before. */
export function formatModified(ms: number | null) {
  if (!ms) return "";
  const d = new Date(ms);
  const now = new Date();
  const time = format("time", (l) => new Intl.DateTimeFormat(l, { hour: "2-digit", minute: "2-digit" })).format(d);
  if (d.toDateString() === now.toDateString()) return time;
  const thisYear = d.getFullYear() === now.getFullYear();
  const dates = thisYear
    ? format("date", (l) => new Intl.DateTimeFormat(l, { day: "numeric", month: "short" }))
    : format("dateYear", (l) => new Intl.DateTimeFormat(l, { day: "numeric", month: "short", year: "numeric" }));
  // Russian adds a dot after the month and a suffix after the year: both go.
  const date = dates.format(d).replace(".", "").replace(/ \u0433\.?$/, "");
  return thisYear ? `${date} ${time}` : date;
}

/** `0o754` -> "rwxr-xr--". */
function formatMode(mode: number | null) {
  if (mode == null) return "";
  return [6, 3, 0].map((s) => ((mode >> s) & 4 ? "r" : "-") + ((mode >> s) & 2 ? "w" : "-") + ((mode >> s) & 1 ? "x" : "-")).join("");
}

/** Folders first, then by the chosen column. */
export function sortEntries(list: FileEntry[], by: SortBy, desc: boolean) {
  const key = (e: FileEntry) => (by === "size" ? e.size : by === "modified" ? (e.modified ?? 0) : 0);
  const loose = format("sortBase", (l) => new Intl.Collator(l, { numeric: true, sensitivity: "base" }));
  const exact = format("sort", (l) => new Intl.Collator(l, { numeric: true }));
  return [...list].sort((a, b) => {
    const dirs = Number(b.kind === "dir") - Number(a.kind === "dir");
    if (dirs) return dirs;
    const k = by === "name" ? loose.compare(a.name, b.name) : key(a) - key(b) || exact.compare(a.name, b.name);
    return desc ? -k : k;
  });
}

/** A shell command that goes to `path`. */
const cdTo = (path: string) => `cd '${path.replace(/'/g, `'\\''`)}'`;

/** "www-data:www-data", with ids where the server didn't give names. */
function ownerText(e: FileEntry, names: FileNames | null) {
  if (e.uid == null && e.gid == null) return "";
  const user = e.uid == null ? "" : (names?.users[e.uid] ?? String(e.uid));
  const group = e.gid == null ? "" : (names?.groups[e.gid] ?? String(e.gid));
  return `${user}:${group}`;
}

const SPLIT_KEY = "detour.sftpSplit";

/** The share of an SFTP tab's width this computer's side last had. */
function savedSplit() {
  try {
    const v = Number(localStorage.getItem(SPLIT_KEY));
    return v > 0.1 && v < 0.9 ? v : 0.5;
  } catch {
    return 0.5;
  }
}

/**
 * The divider between the two sides. It moves the left side's width itself,
 * frame by frame, and keeps it once let go: the lists don't redraw while it moves.
 */
function useSplit() {
  const [split, setSplit] = useState(savedSplit);
  const box = useRef<HTMLDivElement>(null);
  const left = useRef<HTMLDivElement>(null);
  const keep = (v: number) => {
    setSplit(v);
    try {
      localStorage.setItem(SPLIT_KEY, String(v));
    } catch {
      /* private mode: this tab keeps it */
    }
  };
  const start = (e: React.MouseEvent) => {
    if (e.button !== 0 || !box.current || !left.current) return;
    e.preventDefault();
    const rect = box.current.getBoundingClientRect();
    const min = Math.min(240 / rect.width, 0.45);
    let x = e.clientX;
    let next = split;
    let frame = 0;
    // A cover over the window holds the cursor: nothing below has to be restyled.
    const cover = Object.assign(document.createElement("div"), { className: "resize-capture" });
    document.body.append(cover);
    const apply = () => {
      frame = 0;
      next = Math.min(Math.max((x - rect.left) / rect.width, min), 1 - min);
      if (left.current) left.current.style.width = `${next * 100}%`;
    };
    const move = (ev: MouseEvent) => {
      x = ev.clientX;
      if (!frame) frame = requestAnimationFrame(apply);
    };
    const up = () => {
      window.removeEventListener("mousemove", move);
      window.removeEventListener("mouseup", up);
      cancelAnimationFrame(frame);
      cover.remove();
      keep(next);
    };
    window.addEventListener("mousemove", move);
    window.addEventListener("mouseup", up);
  };
  const reset = () => {
    if (left.current) left.current.style.width = "50%";
    keep(0.5);
  };
  return { box, left, width: `${split * 100}%`, start, reset };
}

const LOCAL_HIDDEN = "detour.files.localHidden";
const LOCAL_HIDDEN_PANE = "detour.files.localHiddenPane";

function savedHidden(key: string, fallback: boolean) {
  try {
    const v = localStorage.getItem(key);
    return v === null ? fallback : v === "1";
  } catch {
    return fallback;
  }
}

/** An SFTP tab or pane: this computer on the left, the server on the right (or which host to open). */
export function FilesView({ host, inPane = false, active, onStatus, onClose, onPickHost }: Props) {
  const [localDir, setLocalDir] = useState<string | null>(null);
  const [localRefresh, setLocalRefresh] = useState(0);
  const [remoteDir, setRemoteDir] = useState<string | null>(null);
  const remote = useRef<RemoteHandle | null>(null);
  const target = host ? remoteDir : null;
  const t = useT().files;
  const drag = usePaneDrag((to) => (to === "remote" ? (target ? t.local.uploadTo(target) : null) : localDir ? t.downloadTo(localDir) : null));
  const split = useSplit();
  // This computer's side can be hidden when only the server matters; remembered on this device,
  // apart for a pane of a split, which is narrow and shows only the server unless asked.
  const [hiddenIn, setHiddenIn] = useState(() => ({ tab: savedHidden(LOCAL_HIDDEN, false), pane: savedHidden(LOCAL_HIDDEN_PANE, true) }));
  const localHidden = inPane ? hiddenIn.pane : hiddenIn.tab;
  const hideLocal = (on: boolean) => {
    setHiddenIn((h) => (inPane ? { ...h, pane: on } : { ...h, tab: on }));
    try {
      localStorage.setItem(inPane ? LOCAL_HIDDEN_PANE : LOCAL_HIDDEN, on ? "1" : "0");
    } catch {
      /* private mode: for this run */
    }
  };
  // Without a server there is nothing to show instead.
  const hidden = localHidden && !!host;
  return (
    <div className="files">
      {drag.view}
      <div className="files-panes" ref={split.box}>
        <div className={`files-left ${hidden ? "hidden" : ""}`} ref={split.left} style={{ width: split.width }}>
          <LocalPane dir={localDir} onDir={setLocalDir} refreshKey={localRefresh} target={target} onUpload={(items) => remote.current?.upload(items)} onDragRows={drag.start("local")} onHide={host ? () => hideLocal(true) : undefined} />
        </div>
        <div className={`files-divider ${hidden ? "hidden" : ""}`} onMouseDown={split.start} onDoubleClick={split.reset} />
        {host ? (
          <RemotePane
            key={host.id}
            host={host}
            active={active}
            onStatus={onStatus}
            onClose={onClose}
            localDir={localDir}
            onDownloaded={() => setLocalRefresh((n) => n + 1)}
            onFolder={setRemoteDir}
            handle={remote}
            onDragRows={drag.start("remote")}
            onShowLocal={hidden ? () => hideLocal(false) : undefined}
          />
        ) : (
          <div className="files-pane remote">
            <HostChooser onPick={onPickHost} />
          </div>
        )}
      </div>
    </div>
  );
}

function RemotePane({ host, active, onStatus, onClose, localDir, onDownloaded, onFolder, handle, onDragRows, onShowLocal }: RemoteProps) {
  const t = useT();
  const { update, toast, applyTeamView, connect: openTerminal, settings } = useStore();
  const [phase, setPhase] = useState<Phase>({ kind: "connecting" });
  const [path, setPath] = useState("");
  const [entries, setEntries] = useState<FileEntry[] | null>(null);
  const [loading, setLoading] = useState(false);
  const [listError, setListError] = useState<string | null>(null);
  // Selected names; the cursor is the one keys move from.
  const [sel, setSel] = useState<string[]>([]);
  const [cursor, setCursor] = useState<string | null>(null);
  const anchor = useRef<string | null>(null);
  const [sort, setSort] = useState<{ by: SortBy; desc: boolean }>({ by: "name", desc: false });
  const [renaming, setRenaming] = useState<string | null>(null);
  const [creating, setCreating] = useState(false);
  const [removing, setRemoving] = useState<FileEntry[] | null>(null);
  // Full paths being deleted right now.
  const [deleting, setDeleting] = useState<string[]>([]);
  const [replacing, setReplacing] = useState<{ items: LocalFile[]; existing: string[] } | null>(null);
  const [chmodding, setChmodding] = useState<FileEntry | null>(null);
  const [chowning, setChowning] = useState<FileEntry | null>(null);
  const [linking, setLinking] = useState<{ target: string } | null>(null);
  const [names, setNames] = useState<FileNames | null>(null);
  const [transfers, setTransfers] = useState<Transfer[]>([]);
  const [dragOver, setDragOver] = useState(false);
  const [editingPath, setEditingPath] = useState<string | null>(null);
  const [menuAt, setMenuAt] = useState<{ x: number; y: number; entry: FileEntry } | null>(null);
  const [choosing, setChoosing] = useState<FileEntry | null>(null);
  const listRef = useRef<HTMLDivElement>(null);
  // Async results must see the latest folder, not the one of the render that started them.
  const pathRef = useRef(path);
  pathRef.current = path;
  const conn = phase.kind === "ready" ? phase : null;
  const cb = useRef(onStatus);
  cb.current = onStatus;

  const sorted = useMemo(() => (entries ? sortEntries(entries, sort.by, sort.desc) : null), [entries, sort]);
  const picked = sorted?.filter((e) => sel.includes(e.name)) ?? [];

  useEffect(() => {
    cb.current(phase.kind === "ready" ? "connected" : phase.kind === "failed" ? "failed" : "connecting");
  }, [phase.kind]);

  /* ---------- connecting ---------- */

  const connect = useCallback(
    async (answer: { secret?: string; secretKind?: SecretKind; remember?: boolean; trust?: string } = {}) => {
      setPhase({ kind: "connecting" });
      try {
        const opened = await api.filesOpen(host, answer.secret ?? null, answer.trust ?? null);
        setPhase({ kind: "ready", ...opened });
        // Owners show as ids until (and unless) the server tells their names.
        api.filesNames(opened.id).then(setNames, () => {});
        update((w) => ({ ...w, hosts: w.hosts.map((h) => (h.id === host.id ? { ...h, lastConnected: Date.now() } : h)) }));
        if (answer.secret && answer.remember && answer.secretKind) {
          try {
            await api.secretSave(host, answer.secretKind, answer.secret);
            // In a team the secret may have gone to your own login rather than the shared one: ask the core.
            if (host.access !== undefined && api.real) applyTeamView(await api.teamSync(host.vaultId));
            else if (answer.secretKind === "password") update((w) => ({ ...w, hosts: w.hosts.map((h) => (h.id === host.id ? { ...h, hasPassword: true } : h)) }));
          } catch (e) {
            toast({ text: errorText(e), tone: "error" });
          }
        }
        void open(opened.id, opened.home);
      } catch (e) {
        if (isCoreError(e) && e.kind === "needSecret") return setPhase({ kind: "secret", secret: e.secret, trust: answer.trust });
        if (isCoreError(e) && e.kind === "authFailed" && answer.secret) return setPhase({ kind: "secret", secret: e.secret ?? "password", trust: answer.trust, error: errorText(e) });
        if (isCoreError(e) && e.kind === "hostKeyUnknown") return setPhase({ kind: "trust", fingerprint: e.fingerprint, via: e.via, trusted: answer.trust });
        if (isCoreError(e) && e.kind === "hostKeyChanged") return setPhase({ kind: "changed", expected: e.expected, actual: e.actual, via: e.via, trusted: answer.trust });
        setPhase({ kind: "failed", error: errorText(e) });
      }
    },
    // `open` only uses refs and setters.
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [host, update, toast, applyTeamView],
  );

  useEffect(() => {
    void connect();
    // A browser is bound to the host it was opened with.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // Close the connection with the tab.
  const idRef = useRef<string | null>(null);
  idRef.current = conn?.id ?? null;
  useEffect(() => () => void (idRef.current && api.filesClose(idRef.current)), []);

  /* ---------- selection ---------- */

  const selectOnly = (name: string | null) => {
    setSel(name ? [name] : []);
    setCursor(name);
    anchor.current = name;
  };

  /** Selects from the anchor to `name`, as Shift does. */
  const selectRange = (name: string) => {
    if (!sorted) return;
    const names = sorted.map((e) => e.name);
    const a = names.indexOf(anchor.current ?? name);
    const b = names.indexOf(name);
    setSel(names.slice(Math.min(a, b), Math.max(a, b) + 1));
    setCursor(name);
  };

  const toggleRow = (name: string) => {
    setSel((s) => (s.includes(name) ? s.filter((n) => n !== name) : [...s, name]));
    setCursor(name);
    anchor.current = name;
  };

  const clickRow = (ev: React.MouseEvent, name: string) => {
    if (ev.shiftKey && anchor.current) return selectRange(name);
    if (ev.ctrlKey || ev.metaKey) {
      setSel((s) => (s.includes(name) ? s.filter((n) => n !== name) : [...s, name]));
      setCursor(name);
      anchor.current = name;
      return;
    }
    selectOnly(name);
  };

  /* ---------- browsing ---------- */

  /** Shows a folder; `select` picks an entry in it. */
  const open = async (id: string, dir: string, select?: string | null) => {
    setLoading(true);
    try {
      const list = await api.filesList(id, dir);
      setPath(dir);
      setEntries(list);
      setListError(null);
      selectOnly(select !== undefined ? select : sortEntries(list, sort.by, sort.desc)[0]?.name ?? null);
      setRenaming(null);
      setCreating(false);
    } catch (e) {
      if (pathRef.current) toast({ text: errorText(e), tone: "error" });
      else setListError(errorText(e));
    } finally {
      setLoading(false);
    }
  };

  const go = (dir: string, select?: string | null) => conn && open(conn.id, dir, select);
  const refresh = (select?: string | null) => go(pathRef.current, select === undefined ? cursor : select);

  const up = async () => {
    if (!conn || path === "/") return;
    const from = path.replace(/\/+$/, "").split("/").pop() ?? null;
    let target = parentOf(path);
    // A path that came through a link: ask the server where its parent really is.
    try {
      target = await api.filesResolve(conn.id, join(path, ".."));
    } catch {
      /* the plain parent will do */
    }
    void go(target, from);
  };

  const enter = async (e: FileEntry) => {
    if (!conn) return;
    if (e.kind === "dir") return go(join(path, e.name));
    if (e.kind === "link") {
      // A link to a folder opens it; a link to a file downloads.
      try {
        await api.filesList(conn.id, join(path, e.name));
        return go(join(path, e.name));
      } catch {
        /* not a folder */
      }
    }
    void download([e]);
  };

  const toggleSort = (by: SortBy) => setSort((s) => (s.by === by ? { by, desc: !s.desc } : { by, desc: by !== "name" }));

  /* ---------- transfers ---------- */

  const patchTransfer = (id: string, p: Partial<Transfer>) => setTransfers((ts) => ts.map((t) => (t.id === id ? { ...t, ...p } : t)));
  const dropTransfer = (id: string) => setTransfers((ts) => ts.filter((t) => t.id !== id));

  const run = async (t: Transfer, work: (onProgress: (done: number, total: number) => void) => Promise<unknown>) => {
    setTransfers((ts) => [...ts, t]);
    try {
      await work((done, total) => patchTransfer(t.id, { done, total }));
      patchTransfer(t.id, { state: "done" });
      setTimeout(() => dropTransfer(t.id), 4000);
      return true;
    } catch (e) {
      if (isCoreError(e) && e.kind === "cancelled") dropTransfer(t.id);
      else patchTransfer(t.id, { state: "error", error: errorText(e) });
      return false;
    }
  };

  const transfer = (kind: Transfer["kind"], name: string, total = 0): Transfer => ({ id: uid("t"), kind, name, dir: path, done: 0, total, started: Date.now(), state: "active" });

  /** Into the folder open on this computer's side; without one, one file where the user says and more into a folder they pick. */
  const download = async (items: FileEntry[]) => {
    if (!conn || items.length === 0) return;
    if (localDir) {
      for (const e of items) {
        const t = transfer("down",e.name, e.kind === "dir" ? 0 : e.size);
        void run(t, (p) => api.filesDownloadInto(conn.id, join(t.dir, e.name), localDir, t.id, p)).then((ok) => void (ok && onDownloaded()));
      }
      return;
    }
    const [only] = items;
    if (items.length === 1 && only && only.kind !== "dir") {
      const local = await api.pickDownloadTarget(only.name);
      if (!local) return;
      const t = transfer("down",only.name, only.size);
      await run(t, (p) => api.filesDownload(conn.id, join(t.dir, only.name), local, t.id, p));
      return;
    }
    const into = await api.pickDownloadFolder();
    if (!into) return;
    for (const e of items) {
      const t = transfer("down",e.name, e.kind === "dir" ? 0 : e.size);
      void run(t, (p) => api.filesDownloadInto(conn.id, join(t.dir, e.name), into, t.id, p));
    }
  };

  const upload = (items: LocalFile[], force = false) => {
    if (!conn || items.length === 0) return;
    const existing = items.filter((f) => entries?.some((e) => e.name === f.name)).map((f) => f.name);
    if (existing.length && !force) return setReplacing({ items, existing });
    const dir = path;
    for (const f of items) {
      const t = transfer("up",f.name);
      void run(t, (p) => api.filesUpload(conn.id, f, join(dir, f.name), existing.includes(f.name), t.id, p)).then((ok) => void (ok && pathRef.current === dir && refresh(f.name)));
    }
  };

  // Files and folders dragged in from the system, or sent from this computer's side.
  const uploadRef = useRef(upload);
  uploadRef.current = upload;
  const downloadRef = useRef<(items: FileEntry[]) => void>(() => {});
  downloadRef.current = (items) => void download(items);
  useEffect(() => {
    handle.current = { upload: (items) => uploadRef.current(items), download: (items) => downloadRef.current(items) };
    return () => void (handle.current = null);
  }, [handle]);

  /* ---------- editing in another app: a copy here, sent back each time it is saved ---------- */

  const edits = useRef(new Map<string, { remote: string; dir: string; name: string; modified: number | null; sending: boolean }>());
  const [editCount, setEditCount] = useState(0);

  const edit = async (e: FileEntry, editor: Editor | null) => {
    if (!conn) return;
    const remote = join(path, e.name);
    try {
      const local = await api.editCopyPath(e.name);
      const t = transfer("down",e.name, e.size);
      if (!(await run(t, (p) => api.filesDownload(conn.id, remote, local, t.id, p)))) return;
      edits.current.set(local, { remote, dir: path, name: e.name, modified: await api.localModified(local), sending: false });
      setEditCount(edits.current.size);
      await openIn(local, editor);
    } catch (err) {
      toast({ text: errorText(err), tone: "error" });
    }
  };

  // Each save in the editor goes to the server.
  useEffect(() => {
    if (!conn || editCount === 0) return;
    const timer = setInterval(() => {
      for (const [local, ed] of edits.current) {
        if (ed.sending) continue;
        void api.localModified(local).then((m) => {
          if (m === null) return void edits.current.delete(local);
          if (m === ed.modified) return;
          ed.modified = m;
          ed.sending = true;
          const t: Transfer = { ...transfer("up",ed.name), dir: ed.dir };
          void run(t, (p) => api.filesUpload(conn.id, { path: local, name: ed.name }, ed.remote, true, t.id, p)).then((ok) => {
            ed.sending = false;
            if (ok && pathRef.current === ed.dir) void refresh(ed.name);
          });
        });
      }
    }, 1500);
    return () => clearInterval(timer);
    // `run`, `transfer` and `refresh` only use setters and refs.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [conn?.id, editCount]);
  const shown = conn && entries ? path : null;
  useEffect(() => onFolder(shown), [shown]);
  const ready = !!conn && entries !== null;
  useEffect(() => {
    if (!active || !ready) return;
    let stop = () => {};
    let gone = false;
    void api
      .onFileDrop((e) => {
        if (e.type === "drop") {
          setDragOver(false);
          uploadRef.current(e.files);
        } else setDragOver(e.type !== "leave");
      })
      .then((un) => (gone ? un() : (stop = un)));
    return () => {
      gone = true;
      stop();
      setDragOver(false);
    };
  }, [active, ready]);

  /* ---------- changes ---------- */

  // Keys go to the list again once an inline field or a dialog is gone.
  const focusList = () => requestAnimationFrame(() => listRef.current?.focus());

  const mkdir = async (name: string) => {
    setCreating(false);
    focusList();
    if (!conn || !name.trim()) return;
    try {
      await api.filesMkdir(conn.id, join(path, name.trim()));
      void refresh(name.trim());
    } catch (e) {
      toast({ text: errorText(e), tone: "error" });
    }
  };

  const rename = async (from: string, to: string) => {
    setRenaming(null);
    focusList();
    if (!conn || !to.trim() || to.trim() === from) return;
    try {
      await api.filesRename(conn.id, join(path, from), join(path, to.trim()));
      void refresh(to.trim());
    } catch (e) {
      toast({ text: errorText(e), tone: "error" });
    }
  };

  /** Each item goes as a transfer with its progress; the rows stay greyed out until it is gone. */
  const remove = async (items: FileEntry[]) => {
    if (!conn || !sorted) return;
    const fresh = items.filter((e) => !deleting.includes(join(path, e.name)));
    if (!fresh.length) return;
    const idx = sorted.findIndex((x) => x.name === fresh[0]!.name);
    const left = sorted.filter((x) => !fresh.some((i) => i.name === x.name));
    const paths = fresh.map((e) => join(path, e.name));
    const next = left[Math.min(Math.max(idx, 0), left.length - 1)]?.name ?? null;
    setDeleting((d) => [...d, ...paths]);
    selectOnly(next);
    await Promise.all(
      fresh.map((e) => {
        const t = transfer("remove", e.name);
        return run(t, (p) => api.filesRemove(conn.id, join(t.dir, e.name), t.id, p));
      }),
    );
    setDeleting((d) => d.filter((p) => !paths.includes(p)));
    // Still in that folder: keep the row the cursor moved to.
    void refresh(pathRef.current === path ? next : undefined);
  };

  const chmod = async (e: FileEntry, mode: number) => {
    if (!conn) return;
    try {
      await api.filesChmod(conn.id, join(path, e.name), mode);
      toast({ text: tr().files.modeSet(e.name, formatMode(mode)), tone: "success" });
      void refresh(e.name);
    } catch (err) {
      toast({ text: errorText(err), tone: "error" });
    }
  };

  const chown = async (e: FileEntry, uid: number, gid: number) => {
    if (!conn) return;
    try {
      await api.filesChown(conn.id, join(path, e.name), uid, gid);
      toast({ text: tr().files.ownerSet(e.name, ownerText({ ...e, uid, gid }, names)), tone: "success" });
      void refresh(e.name);
    } catch (err) {
      toast({ text: errorText(err), tone: "error" });
    }
  };

  const symlink = async (name: string, target: string) => {
    if (!conn) return;
    try {
      await api.filesSymlink(conn.id, join(path, name), target);
      void refresh(name);
    } catch (err) {
      toast({ text: errorText(err), tone: "error" });
    }
  };

  const closeMenu = useCallback(() => setMenuAt(null), []);

  const copyPath = async (e: FileEntry) => {
    const p = join(path, e.name);
    toast((await copyText(p)) ? { text: tr().files.pathCopied(p), tone: "success" } : { text: tr().common.copyFailed, tone: "error" });
  };

  /* ---------- keyboard ---------- */

  useEffect(() => {
    if (active && ready) requestAnimationFrame(() => listRef.current?.focus());
  }, [active, ready]);

  const onListKey = (ev: React.KeyboardEvent) => {
    if (!sorted || renaming || creating || removing || replacing || chmodding || chowning || linking || (ev.target as HTMLElement).tagName === "INPUT") return;
    const i = sorted.findIndex((e) => e.name === cursor);
    const cur = sorted[i];
    const move = (to: number) => {
      ev.preventDefault();
      const e = sorted[Math.max(0, Math.min(sorted.length - 1, to))];
      if (!e) return;
      if (ev.shiftKey) selectRange(e.name);
      else selectOnly(e.name);
      revealRow(listRef.current, sorted.indexOf(e));
    };
    if (ev.key === "ArrowDown") move(i + 1);
    else if (ev.key === "ArrowUp") move(i - 1);
    else if (ev.key === "Home") move(0);
    else if (ev.key === "End") move(sorted.length - 1);
    else if (ev.key === "Enter" && cur) void (picked.length > 1 ? download(picked) : enter(cur));
    else if (hit(ev, "parentDir")) void up();
    else if (hit(ev, "removeFile") && picked.length) setRemoving(picked);
    else if (hit(ev, "rename") && cur) setRenaming(cur.name);
    else if (ev.key === "Escape" && sel.length > 1) selectOnly(cursor);
    else if (hit(ev, "refresh")) {
      ev.preventDefault();
      void refresh();
    } else if (hit(ev, "selectAll")) {
      ev.preventDefault();
      setSel(sorted.map((e) => e.name));
    } else if (hit(ev, "editPath")) {
      ev.preventDefault();
      setEditingPath(path);
    }
  };

  /** The menu of a row; for a row in a selection of several, what applies to all of them. */
  const rowMenu = (e: FileEntry): MenuItem[] => {
    const many = picked.length > 1 && sel.includes(e.name);
    if (many) {
      return [
        { label: t.files.download, icon: Download, onSelect: () => void download(picked) },
        { label: t.common.delete, icon: Trash2, danger: true, hint: keysOf("removeFile"), onSelect: () => setRemoving(picked) },
      ];
    }
    const isFile = e.kind !== "dir";
    return [
      ...(e.kind === "dir" ? [{ label: t.files.menu.open, icon: FolderOpen, onSelect: () => void enter(e) }] : []),
      ...(isFile ? [{ label: settings.editor ? `${t.files.menu.edit} · ${settings.editor.name}` : t.files.menu.edit, icon: FilePen, onSelect: () => void edit(e, settings.editor) }] : []),
      ...(isFile && !api.flatpak ? [{ label: t.files.menu.editIn, icon: AppWindow, onSelect: () => setChoosing(e) }] : []),
      { label: localDir ? t.files.downloadTo(lastPart(localDir)) : t.files.download, icon: Download, onSelect: () => void download([e]) },
      { label: t.files.menu.copyPath, icon: Copy, onSelect: () => void copyPath(e) },
      ...(e.kind === "dir" ? [{ label: t.files.bar.terminalHere, icon: SquareTerminal, onSelect: () => openTerminal(host.id, cdTo(join(path, e.name))) }] : []),
      { label: t.files.menu.permissions, icon: KeyRound, onSelect: () => setChmodding(e) },
      ...(e.uid != null ? [{ label: t.files.menu.owner, icon: UserCog, onSelect: () => setChowning(e) }] : []),
      { label: t.common.rename, icon: Pencil, hint: keysOf("rename"), onSelect: () => setRenaming(e.name) },
      { label: t.common.delete, icon: Trash2, danger: true, hint: keysOf("removeFile"), onSelect: () => setRemoving([e]) },
    ];
  };

  // The rows are made again only when what they show changes, not on every render of
  // the pane (folding the sidebar, a transfer's progress): a folder can hold thousands.
  // Their handlers reach the pane's latest state through `live` when they run.
  const live = useRef({ clickRow, toggleRow, enter, onDragRows, download, selectOnly, setMenuAt, rename, rowMenu, picked });
  live.current = { clickRow, toggleRow, enter, onDragRows, download, selectOnly, setMenuAt, rename, rowMenu, picked };
  const renderRow = useCallback(
    (e: FileEntry) => {
      const Icon = e.kind === "dir" ? Folder : e.kind === "link" ? Link2 : File;
      const isSel = sel.includes(e.name);
      const busy = deleting.includes(join(path, e.name));
      return (
        <div
          key={e.name}
          data-name={e.name}
          role="row"
          aria-selected={isSel}
          aria-busy={busy || undefined}
          className={`files-row ${isSel ? "selected" : ""} ${cursor === e.name ? "cursor" : ""} ${busy ? "busy" : ""}`}
          onClick={(ev) => live.current.clickRow(ev, e.name)}
          onDoubleClick={() => void live.current.enter(e)}
          onMouseDown={(ev) => {
            const items = isSel ? live.current.picked : [e];
            live.current.onDragRows(ev, items.length === 1 ? e.name : t.files.items(items.length), () => void live.current.download(items));
          }}
          onContextMenu={(ev) => {
            ev.preventDefault();
            if (!isSel) live.current.selectOnly(e.name);
            live.current.setMenuAt({ x: ev.clientX, y: ev.clientY, entry: e });
          }}
        >
          <RowLead icon={Icon} kind={e.kind} checked={isSel} onToggle={() => live.current.toggleRow(e.name)} />
          {renaming === e.name ? (
            <NameInput initial={e.name} onDone={(v) => void live.current.rename(e.name, v ?? e.name)} />
          ) : (
            <span className="files-name">{e.name}</span>
          )}
          <span className="files-size">{e.kind === "dir" ? "" : formatBytes(e.size)}</span>
          <span className="files-date">{formatModified(e.modified)}</span>
          <span className="files-owner mono" title={ownerText(e, names)}>{ownerText(e, names)}</span>
          <span className="files-mode mono">{formatMode(e.permissions)}</span>
          <RowActions show={isSel}>
            <IconButton icon={Download} label={localDir ? t.files.downloadTo(lastPart(localDir)) : t.files.download} onClick={(ev) => (ev.stopPropagation(), void live.current.download([e]))} />
            <Menu
              trigger={(toggle, isOpen) => <IconButton icon={Ellipsis} label={t.files.more} className={isOpen ? "pressed" : ""} onClick={toggle} />}
              items={() => live.current.rowMenu(e)}
            />
          </RowActions>
        </div>
      );
    },
    [sel, cursor, deleting, path, renaming, localDir, t, names],
  );

  /* ---------- view ---------- */

  if (!conn || sorted === null) {
    return (
      <div className="files-pane remote">
        <div className="files-center">
          <Gate host={host} phase={phase} listError={listError} connect={connect} retryList={() => conn && open(conn.id, conn.home)} onClose={onClose} />
        </div>
      </div>
    );
  }

  const where = path === "/" ? "/" : path.split("/").pop();
  const SortMark = ({ by }: { by: SortBy }) => (sort.by === by ? sort.desc ? <ChevronDown size={12} /> : <ChevronUp size={12} /> : null);

  return (
    <div
      className="files-pane remote"
      onDragOver={(e) => !api.real && (e.preventDefault(), setDragOver(true))}
      onDragLeave={(e) => !api.real && e.currentTarget === e.target && setDragOver(false)}
      onDrop={(e) => {
        if (api.real) return;
        e.preventDefault();
        setDragOver(false);
        upload(api.droppedFiles(e.dataTransfer.files));
      }}
    >
      <div className="files-bar">
        {onShowLocal && <IconButton icon={PanelLeftOpen} label={t.files.local.show} onClick={onShowLocal} />}
        <span className="files-side" title={host.label}><Server size={15} /></span>
        <IconButton icon={ArrowUp} label={t.files.bar.up} disabled={path === "/"} onClick={() => void up()} />
        <IconButton icon={House} label={t.files.bar.home} disabled={path === conn.home} onClick={() => void go(conn.home)} />
        {editingPath !== null ? (
          <input
            className="input mono files-path-input"
            autoFocus
            value={editingPath}
            onChange={(e) => setEditingPath(e.target.value)}
            onFocus={(e) => e.target.select()}
            onBlur={() => setEditingPath(null)}
            onKeyDown={(e) => {
              if (e.key === "Escape") {
                setEditingPath(null);
                listRef.current?.focus();
              }
              if (e.key === "Enter" && editingPath.trim()) {
                const to = editingPath.trim();
                setEditingPath(null);
                void go(to.startsWith("/") ? to : join(path, to));
                listRef.current?.focus();
              }
            }}
          />
        ) : (
          <Crumbs path={path} onGo={(p) => void go(p)} onEdit={() => setEditingPath(path)} />
        )}
        {loading && <Loader2 size={14} className="spin muted" />}
        <IconButton icon={RotateCw} label={t.files.bar.refresh} onClick={() => void refresh()} />
        <IconButton icon={SquareTerminal} label={t.files.bar.terminalHere} onClick={() => openTerminal(host.id, cdTo(path))} />
        <IconButton icon={FolderPlus} label={t.files.bar.newFolder} onClick={() => setCreating(true)} />
        <IconButton icon={FileSymlink} label={t.files.bar.newLink} onClick={() => setLinking({ target: cursor ? join(path, cursor) : "" })} />
        <Button size="sm" variant="primary" icon={Download} disabled={picked.length === 0} title={localDir ? t.files.downloadTo(localDir) : t.files.download} onClick={() => void download(picked)}>
          <span className="btn-label">{t.files.download}</span>
        </Button>
      </div>

      {picked.length > 1 && (
        <div className="files-selbar">
          <span>{t.files.selected(picked.length)}</span>
          <Button size="sm" icon={Download} onClick={() => void download(picked)}>{t.files.download}</Button>
          <Button size="sm" variant="ghost" icon={Trash2} className="danger-text" onClick={() => setRemoving(picked)}>{t.common.delete}</Button>
          <span className="grow" />
          <IconButton icon={X} label={t.files.clearSelection} onClick={() => selectOnly(cursor)} />
        </div>
      )}

      <div className={`files-list ${picked.length > 1 ? "multi" : ""}`} ref={listRef} tabIndex={0} onKeyDown={onListKey} role="grid" aria-label={path} aria-multiselectable>
        <div className="files-row files-head" role="row">
          <span />
          <button className="files-sort" onClick={() => toggleSort("name")}>{t.files.columns.name} <SortMark by="name" /></button>
          <button className="files-sort files-size" onClick={() => toggleSort("size")}><SortMark by="size" /> {t.files.columns.size}</button>
          <button className="files-sort" onClick={() => toggleSort("modified")}>{t.files.columns.modified} <SortMark by="modified" /></button>
          <span>{t.files.columns.owner}</span>
          <span>{t.files.columns.permissions}</span>
          <span />
        </div>
        {creating && (
          <div className="files-row selected" role="row">
            <Folder size={15} className="files-icon dir" />
            <NameInput initial={t.files.newFolderName} onDone={(v) => void mkdir(v ?? "")} />
            <span />
            <span />
            <span />
            <span />
            <span />
          </div>
        )}
        <WindowedRows list={listRef} items={sorted} row={renderRow} />
        {sorted.length === 0 && !creating && (
          <div className="files-empty">
            <span>{t.files.empty}</span>
          </div>
        )}
      </div>

      {transfers.length > 0 && (
        <div className="files-transfers">
          {transfers.map((t) => (
            <TransferRow key={t.id} t={t} onCancel={() => void api.filesCancel(t.id)} onDismiss={() => dropTransfer(t.id)} />
          ))}
        </div>
      )}

      {dragOver && (
        <div className="files-drop">
          <Upload size={22} />
          <span>{t.files.dropTo(where ?? "/")}</span>
        </div>
      )}

      {menuAt && <ContextMenu at={menuAt} items={rowMenu(menuAt.entry)} onClose={closeMenu} />}
      {choosing && <EditorChooser onPick={(ed) => void edit(choosing, ed)} onClose={() => setChoosing(null)} />}
      {removing && (
        <ConfirmDialog
          title={removing.length === 1 ? t.files.confirm.removeOne(removing[0]!.name) : t.files.confirm.removeMany(removing.length)}
          body={removing.some((e) => e.kind === "dir") ? t.files.confirm.withContents : undefined}
          confirm={t.common.delete}
          onConfirm={() => void remove(removing)}
          onClose={() => {
            setRemoving(null);
            focusList();
          }}
        />
      )}
      {replacing && (
        <ConfirmDialog
          title={replacing.existing.length === 1 ? t.files.confirm.replaceOne(replacing.existing[0]!) : t.files.confirm.replaceMany(replacing.existing.length)}
          confirm={t.files.confirm.replace}
          onConfirm={() => upload(replacing.items, true)}
          onClose={() => {
            setReplacing(null);
            focusList();
          }}
        />
      )}
      {chmodding && (
        <PermissionsDialog
          entry={chmodding}
          onClose={() => {
            setChmodding(null);
            focusList();
          }}
          onSave={(mode) => void chmod(chmodding, mode)}
        />
      )}
      {chowning && (
        <OwnerDialog
          entry={chowning}
          names={names}
          onClose={() => {
            setChowning(null);
            focusList();
          }}
          onSave={(uid, gid) => void chown(chowning, uid, gid)}
        />
      )}
      {linking && (
        <LinkDialog
          dir={path}
          initialTarget={linking.target}
          onClose={() => {
            setLinking(null);
            focusList();
          }}
          onCreate={(name, target) => void symlink(name, target)}
        />
      )}
    </div>
  );
}

/* ---------- pieces ---------- */


/** Unix permission bits as checkboxes and as a number, kept in step. */
function PermissionsDialog({ entry, onClose, onSave }: { entry: FileEntry; onClose: () => void; onSave: (mode: number) => void }) {
  const t = useT();
  const p = t.files.perms;
  const WHO = [
    { label: p.owner, shift: 6 },
    { label: p.group, shift: 3 },
    { label: p.others, shift: 0 },
  ];
  const WHAT = [
    { label: p.read, bit: 4 },
    { label: p.write, bit: 2 },
    { label: p.execute, bit: 1 },
  ];
  const [mode, setMode] = useState(entry.permissions ?? (entry.kind === "dir" ? 0o755 : 0o644));
  const [octal, setOctal] = useState((mode & 0o777).toString(8).padStart(3, "0"));
  const set = (m: number) => {
    setMode(m);
    setOctal((m & 0o777).toString(8).padStart(3, "0"));
  };
  return (
    <Modal
      title={p.title(entry.name)}
      width={420}
      onClose={onClose}
      onSubmit={() => {
        onSave(mode);
        onClose();
      }}
      footer={
        <>
          <Button type="button" variant="ghost" onClick={onClose}>{t.common.cancel}</Button>
          <Button type="submit" variant="primary">{t.common.save}</Button>
        </>
      }
    >
      <div className="perm-grid">
        <span />
        {WHAT.map((w) => <span key={w.bit} className="perm-head">{w.label}</span>)}
        {WHO.map((who) => (
          <Fragment key={who.label}>
            <span className="perm-who">{who.label}</span>
            {WHAT.map((w) => {
              const bit = w.bit << who.shift;
              return (
                <span key={`${who.shift}-${w.bit}`} className="perm-cell">
                  <Checkbox checked={!!(mode & bit)} onChange={(on) => set(on ? mode | bit : mode & ~bit)}>{""}</Checkbox>
                </span>
              );
            })}
          </Fragment>
        ))}
      </div>
      <Field label={p.octal}>
        <input
          className="input mono perm-octal"
          value={octal}
          maxLength={4}
          onChange={(e) => {
            const v = e.target.value.replace(/[^0-7]/g, "");
            setOctal(v);
            if (v.length >= 3) setMode((mode & ~0o7777) | parseInt(v, 8));
          }}
        />
      </Field>
    </Modal>
  );
}

/** A name or an id from `known` (id -> name); null when it is neither. */
function idOf(text: string, known: Record<string, string> | undefined): number | null {
  const v = text.trim();
  if (/^\d{1,10}$/.test(v) && Number(v) <= 0xffffffff) return Number(v);
  const hit = Object.entries(known ?? {}).find(([, name]) => name === v);
  return hit ? Number(hit[0]) : null;
}

/** Owner and group, by name or id, with the server's names to pick from. */
function OwnerDialog({ entry, names, onClose, onSave }: { entry: FileEntry; names: FileNames | null; onClose: () => void; onSave: (uid: number, gid: number) => void }) {
  const t = useT();
  const o = t.files.owner;
  const nameOf = (id: number | null | undefined, map: Record<string, string> | undefined) => (id == null ? "" : (map?.[id] ?? String(id)));
  const [user, setUser] = useState(nameOf(entry.uid, names?.users));
  const [group, setGroup] = useState(nameOf(entry.gid, names?.groups));
  const [tried, setTried] = useState(false);
  const uid = idOf(user, names?.users);
  const gid = idOf(group, names?.groups);
  return (
    <Modal
      title={o.title(entry.name)}
      width={420}
      onClose={onClose}
      onSubmit={() => {
        setTried(true);
        if (uid === null || gid === null) return;
        onSave(uid, gid);
        onClose();
      }}
      footer={
        <>
          <Button type="button" variant="ghost" onClick={onClose}>{t.common.cancel}</Button>
          <Button type="submit" variant="primary">{t.common.save}</Button>
        </>
      }
    >
      <Field label={o.user} error={tried && uid === null ? o.unknownUser(user.trim()) : null}>
        <input className="input mono" list="files-users" value={user} onChange={(e) => setUser(e.target.value)} />
      </Field>
      <Field label={o.group} error={tried && gid === null ? o.unknownGroup(group.trim()) : null}>
        <input className="input mono" list="files-groups" value={group} onChange={(e) => setGroup(e.target.value)} />
      </Field>
      <datalist id="files-users">{Object.entries(names?.users ?? {}).map(([id, n]) => <option key={id} value={n} />)}</datalist>
      <datalist id="files-groups">{Object.entries(names?.groups ?? {}).map(([id, n]) => <option key={id} value={n} />)}</datalist>
    </Modal>
  );
}

const lastSegment = (path: string) => path.replace(/\/+$/, "").split("/").pop() ?? "";

/** A new symbolic link in `dir`: what it points to (absolute, or relative to `dir`) and its name. */
function LinkDialog({ dir, initialTarget, onClose, onCreate }: { dir: string; initialTarget: string; onClose: () => void; onCreate: (name: string, target: string) => void }) {
  const t = useT();
  const l = t.files.link;
  const [target, setTarget] = useState(initialTarget);
  // A link to something elsewhere takes its name; one here needs a new one.
  const [name, setName] = useState(initialTarget && parentOf(initialTarget) !== dir ? lastSegment(initialTarget) : "");
  const nameRef = useRef<HTMLInputElement>(null);
  useEffect(() => {
    if (initialTarget) requestAnimationFrame(() => nameRef.current?.focus());
  }, [initialTarget]);
  const ok = target.trim() !== "" && name.trim() !== "" && !name.includes("/");
  return (
    <Modal
      title={l.title}
      width={480}
      onClose={onClose}
      onSubmit={() => {
        if (!ok) return;
        onCreate(name.trim(), target.trim());
        onClose();
      }}
      footer={
        <>
          <Button type="button" variant="ghost" onClick={onClose}>{t.common.cancel}</Button>
          <Button type="submit" variant="primary" disabled={!ok}>{l.create}</Button>
        </>
      }
    >
      <Field label={l.target}>
        <input className="input mono" value={target} onChange={(e) => setTarget(e.target.value)} />
      </Field>
      <Field label={l.name}>
        <input ref={nameRef} className="input mono" value={name} onChange={(e) => setName(e.target.value)} />
      </Field>
    </Modal>
  );
}

function Crumbs({ path, onGo, onEdit }: { path: string; onGo: (p: string) => void; onEdit: () => void }) {
  const parts = path.split("/").filter(Boolean);
  const ref = useRef<HTMLDivElement>(null);
  // A long path shows its end: the folder you are in.
  useEffect(() => {
    if (ref.current) ref.current.scrollLeft = ref.current.scrollWidth;
  }, [path]);
  return (
    <div className="files-crumbs" ref={ref} onClick={(e) => e.target === e.currentTarget && onEdit()} title="Ctrl L">
      <button className="crumb" onClick={() => onGo("/")}>/</button>
      {parts.map((p, i) => (
        <span key={i} className="crumb-part">
          {i > 0 && <span className="crumb-sep">/</span>}
          <button className={`crumb ${i === parts.length - 1 ? "current" : ""}`} onClick={() => onGo("/" + parts.slice(0, i + 1).join("/"))}>
            {p}
          </button>
        </span>
      ))}
    </div>
  );
}

/** An inline name field: Enter or leaving it keeps the name, Esc gives null. */
export function NameInput({ initial, onDone }: { initial: string; onDone: (v: string | null) => void }) {
  const [v, setV] = useState(initial);
  const done = useRef(false);
  const finish = (value: string | null) => {
    if (done.current) return;
    done.current = true;
    onDone(value);
  };
  return (
    <input
      className="input files-name-input"
      autoFocus
      value={v}
      onChange={(e) => setV(e.target.value)}
      onFocus={(e) => {
        // Select the name without its extension.
        const dot = initial.lastIndexOf(".");
        e.target.setSelectionRange(0, dot > 0 ? dot : initial.length);
      }}
      onClick={(e) => e.stopPropagation()}
      onDoubleClick={(e) => e.stopPropagation()}
      onBlur={() => finish(v)}
      onKeyDown={(e) => {
        e.stopPropagation();
        if (e.key === "Enter") finish(v);
        if (e.key === "Escape") finish(null);
      }}
    />
  );
}

function TransferRow({ t, onCancel, onDismiss }: { t: Transfer; onCancel: () => void; onDismiss: () => void }) {
  const x = useT().files;
  const pct = t.total ? Math.round((t.done / t.total) * 100) : 0;
  const secs = (Date.now() - t.started) / 1000;
  const removal = t.kind === "remove";
  const speed = !removal && secs >= 1 && t.done ? ` · ${formatBytes(t.done / secs)}${x.perSecond}` : "";
  const count = (n: number) => n.toLocaleString(locale());
  const Icon = t.state === "done" ? Check : removal ? Trash2 : t.kind === "up" ? ArrowUp : ArrowDown;
  return (
    <div className={`transfer ${t.state}`}>
      <Icon size={14} className={t.state === "done" ? "ok-text" : undefined} />
      <span className="transfer-name">{t.name}</span>
      {t.state === "active" && (
        <>
          <span className="transfer-bar"><span style={{ width: `${pct}%` }} /></span>
          <span className="transfer-amount">{t.total ? `${removal ? x.transfer.amount(count(t.done), count(t.total)) : x.transfer.amount(formatBytes(t.done), formatBytes(t.total))}${speed}` : ""}</span>
        </>
      )}
      {t.state === "done" && <span className="transfer-amount ok-text">{removal ? x.transfer.removed : t.kind === "up" ? x.transfer.uploaded : x.transfer.downloaded}</span>}
      {t.state === "error" && <span className="transfer-amount err-text">{t.error}</span>}
      <IconButton icon={X} label={t.state === "active" ? x.transfer.cancel : x.transfer.dismiss} tipSide="left" onClick={t.state === "active" ? onCancel : onDismiss} />
    </div>
  );
}

/** Logging in: progress, the questions a login asks, and failures. */
function Gate({
  host,
  phase,
  listError,
  connect,
  retryList,
  onClose,
}: {
  host: Host;
  phase: Phase;
  listError: string | null;
  connect: (a?: { secret?: string; secretKind?: SecretKind; remember?: boolean; trust?: string }) => void;
  retryList: () => void;
  onClose: () => void;
}) {
  const [value, setValue] = useState("");
  const [remember, setRemember] = useState(true);
  const t = useT();
  const k = t.terminal.hostKey;
  const { toast, ws } = useStore();
  // A key on the way belongs to the jump host, not to this one.
  const keyHost = (phase.kind === "trust" || phase.kind === "changed") && phase.via ? ws.hosts.find((h) => h.id === phase.via) : undefined;
  const keyWhere = keyHost ? `${keyHost.label} · ${keyHost.address}:${keyHost.port}` : `${host.address}:${host.port}`;
  // A rejected password is typed again from scratch.
  useEffect(() => setValue(""), [phase]);
  const where = `${host.address}:${host.port}`;
  // The user it logs in as: a group's or this person's own login, not the shared one.
  const user = loginUser(ws, host);

  if (phase.kind === "connecting" || (phase.kind === "ready" && !listError)) {
    return (
      <div className="files-wait">
        <Loader2 size={18} className="spin" />
        <span>{user}@{host.address}</span>
      </div>
    );
  }

  if (phase.kind === "ready" || phase.kind === "failed") {
    return (
      <div className="hostkey-card danger">
        <div className="hostkey-head">
          <ShieldAlert size={20} />
          <h2>{phase.kind === "failed" ? phase.error : listError}</h2>
        </div>
        <div className="hostkey-host mono">{user}@{where}</div>
        <div className="hostkey-actions">
          <Button variant="ghost" onClick={onClose}>{t.common.close}</Button>
          <Button variant="primary" icon={RotateCw} autoFocus onClick={() => (phase.kind === "ready" ? retryList() : connect())}>{t.common.retry}</Button>
        </div>
      </div>
    );
  }

  if (phase.kind === "secret") {
    const label = phase.secret === "passphrase" ? t.files.gate.passphrase : t.files.gate.password(`${user}@${host.address}`);
    return (
      <form
        className="hostkey-card"
        onSubmit={(e) => {
          e.preventDefault();
          if (value) connect({ secret: value, secretKind: phase.secret, remember, trust: phase.trust });
        }}
      >
        <div className="hostkey-head">
          <FolderOpen size={20} />
          <h2>{host.label}</h2>
        </div>
        <Field label={label} error={phase.error}>
          <PasswordInput value={value} onChange={setValue} invalid={!!phase.error} autoFocus />
        </Field>
        <Checkbox checked={remember} onChange={setRemember}>{t.files.gate.remember}</Checkbox>
        <div className="hostkey-actions">
          <Button type="button" variant="ghost" onClick={onClose}>{t.common.cancel}</Button>
          <Button type="submit" variant="primary" disabled={!value}>{t.common.connect}</Button>
        </div>
      </form>
    );
  }

  if (phase.kind === "trust") {
    return (
      <form
        className="hostkey-card"
        onSubmit={(e) => {
          e.preventDefault();
          connect({ trust: trustMore(phase.trusted, phase.fingerprint) });
        }}
      >
        <div className="hostkey-head">
          <ShieldQuestion size={20} />
          <h2>{k.unknown}</h2>
        </div>
        <div className="hostkey-host mono">{keyWhere}</div>
        <dl className="hostkey-fp">
          <dt>{k.fingerprint}</dt>
          <dd className="mono">{phase.fingerprint}</dd>
        </dl>
        <div className="hostkey-actions">
          <Button type="button" variant="ghost" onClick={onClose}>{t.common.cancel}</Button>
          <Button type="submit" variant="primary" autoFocus>{k.trust}</Button>
        </div>
      </form>
    );
  }

  return (
    <div className="hostkey-card danger">
      <div className="hostkey-head">
        <ShieldAlert size={20} />
        <h2>{k.changed}</h2>
      </div>
      <div className="hostkey-host mono">{keyWhere}</div>
      <dl className="hostkey-fp">
        <dt>{k.was}</dt>
        <dd className="mono">{phase.expected}</dd>
        <dt>{k.now}</dt>
        <dd className="mono">{phase.actual}</dd>
      </dl>
      <div className="hostkey-actions">
        <Button
          variant="ghost"
          className="danger-text"
          onClick={async () => {
            try {
              await api.hostForgetKey(host.vaultId, phase.via ?? host.id);
              connect({ trust: trustMore(phase.trusted, phase.actual) });
            } catch (e) {
              toast({ text: errorText(e), tone: "error" });
            }
          }}
        >
          {k.replace}
        </Button>
        <Button variant="primary" autoFocus onClick={onClose}>{k.stop}</Button>
      </div>
    </div>
  );
}
