import { useMemo, useRef, useState } from "react";
import { Search, X } from "lucide-react";
import type { FileEntry } from "../lib/api";
import { hit } from "../lib/shortcuts";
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
 * The search of a file list: the open folder (`all`) narrowed to the names with what was typed.
 * It is on while `query` isn't null. The best match gets the cursor (`pick`), so Enter opens it.
 */
export function useFileSearch(all: FileEntry[] | null, cursor: string | null, list: React.RefObject<HTMLDivElement | null>, pick: (name: string | null) => void) {
  const [query, setQuery] = useState<string | null>(null);
  const field = useRef<HTMLInputElement>(null);
  // A folder read again must see the search as it is then, not when the reading started.
  const latest = useRef(query);
  latest.current = query;
  const shown = useMemo(() => (all && query ? matching(all, query) : all), [all, query]);

  const reveal = (rows: FileEntry[], name: string | null) => requestAnimationFrame(() => revealRow(list.current, rows.findIndex((e) => e.name === name)));

  const set = (q: string) => {
    setQuery(q);
    if (!all || !q.trim()) return;
    const rows = matching(all, q);
    const best = (rows.find((e) => plain(e.name).startsWith(plain(q))) ?? rows[0])?.name ?? null;
    pick(best);
    reveal(rows, best);
  };

  /** Off, with the keys back in the list; the row found stays under the cursor. */
  const close = () => {
    setQuery(null);
    list.current?.focus();
    const row = cursor ?? all?.[0]?.name ?? null;
    if (!cursor) pick(row);
    if (all) reveal(all, row);
  };

  /** Off, as another folder opens. */
  const reset = () => {
    if (document.activeElement === field.current) list.current?.focus();
    setQuery(null);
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
    /** Off when `name` wouldn't show: the person just made it or named it so. */
    mustShow: (name: string) => {
      if (latest.current && !matching([{ name } as FileEntry], latest.current).length) reset();
    },
    /** The row for the cursor once the folder is read again: `name` if the search shows it. */
    rowIn: (entries: FileEntry[], name: string | null) => {
      if (!latest.current) return name;
      const names = matching(entries, latest.current).map((e) => e.name);
      return [name, cursor].find((n) => n !== null && names.includes(n)) ?? null;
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

/** Ctrl+F anywhere in a file browser's side, but not in its dialogs or other fields. */
export function searchKey(ev: React.KeyboardEvent, search: FileSearch) {
  if (!hit(ev, "searchFiles")) return;
  ev.preventDefault();
  const el = ev.target as HTMLElement;
  if (el === search.field.current || !(el.tagName === "INPUT" || el.closest("[role=dialog]"))) search.open();
}
