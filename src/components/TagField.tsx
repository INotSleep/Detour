import { useId, useMemo, useRef, useState, type KeyboardEvent } from "react";
import { Tag } from "lucide-react";
import { useStore } from "../lib/store";
import { Field } from "./ui";

export function uniqueTags(tags: string[]) {
  const unique = new Map<string, string>();
  for (const raw of tags) {
    const tag = raw.trim();
    if (tag && !unique.has(tag.toLowerCase())) unique.set(tag.toLowerCase(), tag);
  }
  return [...unique.values()];
}

/** Complete only the tag being typed, keeping any tags on either side. */
export function TagField({ label, placeholder, value, onChange }: { label: string; placeholder: string; value: string; onChange: (value: string) => void }) {
  const { ws, vault } = useStore();
  const choices = useMemo(() => uniqueTags(ws.hosts.filter((h) => h.vaultId === vault.id).flatMap((h) => h.tags)), [ws.hosts, vault.id]);
  const input = useRef<HTMLInputElement>(null);
  const id = useId();
  const [caret, setCaret] = useState<number | null>(null);
  const [active, setActive] = useState(-1);
  const parts = value.split(",");
  const index = value.slice(0, caret ?? 0).split(",").length - 1;
  const query = caret == null ? "" : parts[index].trim().toLowerCase();
  const selected = new Set(parts.map((t) => t.trim().toLowerCase()));
  const suggestions: string[] = [];
  if (query) {
    for (const tag of choices) {
      const key = tag.toLowerCase();
      if (key.includes(query) && !selected.has(key)) suggestions.push(tag);
      if (suggestions.length === 5) break;
    }
  }

  const pick = (tag: string) => {
    const before = parts.slice(0, index).map((t) => t.trim());
    const after = parts.slice(index + 1).map((t) => t.trim());
    const prefix = [...before, tag].join(", ") + ", ";
    onChange(prefix + after.join(", "));
    setCaret(null);
    requestAnimationFrame(() => input.current?.setSelectionRange(prefix.length, prefix.length));
  };

  const keyDown = (e: KeyboardEvent<HTMLInputElement>) => {
    if (!suggestions.length || e.nativeEvent.isComposing) return;
    if (e.key === "Escape") {
      e.stopPropagation();
      setCaret(null);
    } else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      const n = suggestions.length;
      setActive(e.key === "ArrowDown" ? (active + 1) % n : active <= 0 ? n - 1 : active - 1);
    } else if (e.key === "Enter" && suggestions[active]) {
      pick(suggestions[active]);
    } else {
      return;
    }
    e.preventDefault();
  };

  return (
    <div className="field tag-field">
      <Field label={label}>
        <input ref={input} className="input" placeholder={placeholder} value={value} autoComplete="off" spellCheck={false}
          role="combobox" aria-autocomplete="list" aria-expanded={suggestions.length > 0}
          aria-controls={suggestions.length ? id : undefined} aria-activedescendant={suggestions[active] ? `${id}-${active}` : undefined}
          onChange={(e) => { setCaret(e.target.selectionStart); setActive(-1); onChange(e.target.value); }}
          onBlur={() => {
            setCaret(null);
            if (value.endsWith(", ")) onChange(value.slice(0, -2));
          }}
          onClick={() => setCaret(null)}
          onKeyDown={keyDown}
        />
      </Field>
      {suggestions.length > 0 && (
        <div className="menu tag-suggestions" role="listbox" id={id} aria-label={label}>
          {suggestions.map((tag, i) => (
            <button type="button" key={tag} role="option" tabIndex={-1} id={`${id}-${i}`} aria-selected={i === active}
              onMouseDown={(e) => e.preventDefault()} onClick={() => pick(tag)}>
              <Tag size={13} /><span className="ellipsis">{tag}</span>
            </button>
          ))}
        </div>
      )}
    </div>
  );
}
