import { useEffect, useMemo, useRef, useState } from "react";
import { Eye, EyeOff, Search, X } from "lucide-react";
import type { FileEntry } from "../lib/api";
import { hit, keysOf } from "../lib/shortcuts";
import { useStore } from "../lib/store";
import { useT } from "../i18n";
import { IconButton } from "./ui";
import { revealRow } from "./FilesView";

// macOS writes the letters of names apart from their accents ("и" and a breve for "й").
const plain = (s: string) => s.normalize("NFC").toLowerCase();

const matching = (list: FileEntry[], query: string) => {
  const q = plain(query);
  return q.trim() ? list.filter((e) => plain(e.name).includes(q)) : list;
};

/** What a key types into the search: a character, without the keys of a shortcut held. */
const typedBy = (ev: React.KeyboardEvent) => {
  const altGr = ev.getModifierState("AltGraph");
  return [...ev.key].length === 1 && !ev.metaKey && (altGr || (!ev.ctrlKey && !ev.altKey)) ? ev.key : null;
};

/**
 * What a file list shows of the open folder (`all`, sorted): without the files whose names start
 * with a dot when those are hidden (Settings), and while `query` isn't null, only the names with
 * what was typed. The best match gets the cursor (`pick`), so Enter opens it.
 */
export function useFileSearch(all: FileEntry[] | null, cursor: string | null, list: React.RefObject<HTMLDivElement | null>, pick: (name: string | null) => void) {
  const { settings } = useStore();
  const dots = settings.showHidden;
  const [query, setQuery] = useState<string | null>(null);
  // Names the person just gave here: they show whatever is hidden, until another folder opens.
  const [made, setMade] = useState<string[]>([]);
  const field = useRef<HTMLInputElement>(null);
  // A folder read again must see the search as it is then, not when the reading started.
  const narrowed = (list: FileEntry[], q: string | null) => {
    // Typed first, a dot asks for the hidden ones.
    const seen = dots || q?.startsWith(".") ? list : list.filter((e) => !e.name.startsWith(".") || made.includes(e.name));
    return q ? matching(seen, q) : seen;
  };
  const latest = useRef({ query, narrowed });
  latest.current = { query, narrowed };
  // `narrowed` is made of `dots` and `made`.
  // eslint-disable-next-line react-hooks/exhaustive-deps
  const shown = useMemo(() => all && narrowed(all, query), [all, query, dots, made]);
  // Hidden just now, a row leaves the cursor to the first that shows.
  useEffect(() => {
    if (shown && cursor && !shown.some((e) => e.name === cursor)) pick(shown[0]?.name ?? null);
    // Only when they are hidden or shown.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [dots]);

  const reveal = (rows: FileEntry[], name: string | null) => requestAnimationFrame(() => revealRow(list.current, rows.findIndex((e) => e.name === name)));

  const set = (q: string) => {
    setQuery(q);
    if (!all || !q.trim()) return;
    const rows = narrowed(all, q);
    const best = (rows.find((e) => plain(e.name).startsWith(plain(q))) ?? rows[0])?.name ?? null;
    pick(best);
    reveal(rows, best);
  };

  /** Off, with the keys back in the list; the row found stays under the cursor. */
  const close = () => {
    setQuery(null);
    list.current?.focus();
    const rows = all && narrowed(all, null);
    const row = rows?.find((e) => e.name === cursor) ?? rows?.[0];
    if (row?.name !== cursor) pick(row?.name ?? null);
    if (rows && row) reveal(rows, row.name);
  };

  const reset = () => {
    if (document.activeElement === field.current) list.current?.focus();
    setQuery(null);
    latest.current.query = null;
  };

  return {
    query,
    shown,
    field,
    set,
    close,
    reset,
    open: () => {
      setQuery((q) => q ?? "");
      field.current?.select();
    },
    /** Another folder opens: it starts without a search. */
    newFolder: () => {
      reset();
      setMade([]);
    },
    /** The person just made `name` or named it so: it shows, without the search if that hid it. */
    mustShow: (name: string) => {
      setMade((m) => [...m, name]);
      if (latest.current.query && !matching([{ name } as FileEntry], latest.current.query).length) reset();
    },
    /**
     * The row for the cursor once a folder is read (`entries`, sorted): `name` if it shows, else
     * the one it was on in the same folder, or the first. Null is for none.
     */
    rowIn: (entries: FileEntry[], name: string | null | undefined, same: boolean) => {
      if (name === null) return null;
      const names = latest.current.narrowed(entries, latest.current.query).map((e) => e.name);
      return [name, same ? cursor : null].find((n) => n && names.includes(n)) ?? names[0] ?? null;
    },
    /** A key in the list that belongs to the search: typing starts it or goes on with it. */
    listKey: (ev: React.KeyboardEvent) => {
      const ch = typedBy(ev);
      let next: string;
      if (query && ev.key === "Backspace" && !ev.ctrlKey && !ev.metaKey && !ev.altKey) next = query.slice(0, -1);
      else if (ch && (query || ch !== " ")) next = (query ?? "") + ch;
      else return false;
      ev.preventDefault();
      set(next);
      field.current?.focus();
      return true;
    },
  };
}

export type FileSearch = ReturnType<typeof useFileSearch>;

/** The search's button in a file list's bar, or its field while it is on. `onListKey` has the list's own keys. */
export function FileSearchField({ search, onListKey, label }: { search: FileSearch; onListKey: (ev: React.KeyboardEvent) => void; label: string }) {
  const t = useT();
  if (search.query === null) return <IconButton icon={Search} label={label} onClick={search.open} />;
  return (
    <label className="search files-search">
      <Search size={14} />
      <input
        ref={search.field}
        autoFocus
        spellCheck={false}
        placeholder={t.files.searchHere}
        aria-label={t.files.searchHere}
        value={search.query}
        onChange={(e) => search.set(e.target.value)}
        onFocus={(e) => e.target.setSelectionRange(e.target.value.length, e.target.value.length)}
        onBlur={() => !search.query?.trim() && search.reset()}
        onKeyDown={(ev) => {
          if (ev.nativeEvent.isComposing) return;
          const ofList = ["ArrowDown", "ArrowUp", "Enter"].includes(ev.key) || (!typedBy(ev) && (hit(ev, "refresh") || hit(ev, "rename") || hit(ev, "editPath")));
          if (ev.key === "Escape" || (ev.key === "Backspace" && !search.query)) {
            ev.preventDefault();
            search.close();
          } else if (ofList) {
            ev.preventDefault();
            onListKey(ev);
          }
        }}
      />
      <IconButton icon={X} label={`${t.common.close} · Esc`} size={13} onClick={search.close} />
    </label>
  );
}

/** Shows or hides the files whose names start with a dot, in every list; it stands in a list's head. */
export function HiddenFilesButton() {
  const t = useT().files;
  const { settings, setSettings } = useStore();
  const on = settings.showHidden;
  const keys = keysOf("hiddenFiles");
  const label = on ? t.hideDots : t.showDots;
  return <IconButton icon={on ? Eye : EyeOff} size={14} tipSide="left" className={`files-dots ${on ? "" : "pressed"}`} label={keys ? `${label} · ${keys}` : label} aria-pressed={!on} onClick={() => setSettings({ showHidden: !on })} />;
}

/** Keys that work anywhere in a file browser's side, but not in its dialogs or other fields. */
export function useSideKeys(search: FileSearch) {
  const { settings, setSettings } = useStore();
  return (ev: React.KeyboardEvent) => {
    const finds = hit(ev, "searchFiles");
    if (!finds && !hit(ev, "hiddenFiles")) return;
    ev.preventDefault();
    const el = ev.target as HTMLElement;
    if (el !== search.field.current && (el.tagName === "INPUT" || el.closest("[role=dialog]"))) return;
    if (finds) search.open();
    else setSettings({ showHidden: !settings.showHidden });
  };
}
