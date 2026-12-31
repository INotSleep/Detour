import { useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Code, CornerDownLeft, Play, Search } from "lucide-react";
import { useT } from "../i18n";
import { api, errorText } from "../lib/api";
import { comboLabel, comboOfEvent, hit } from "../lib/shortcuts";
import { useStore } from "../lib/store";
import { isFor } from "../lib/tags";
import type { AgentMark, Host, Snippet } from "../lib/types";
import { marked } from "./Agents";
import { Button, Modal, useModalLayer } from "./ui";

const INSERT = "Enter";
const RUN = "Mod+Enter";

/** A snippet an agent changed, before it first runs: its command, shown, and a yes. */
export function AgentSnippetDialog({ snippet, mark, run = true, onConfirm, onClose }: { snippet: Snippet; mark: AgentMark; run?: boolean; onConfirm: () => void; onClose: () => void }) {
  const t = useT();
  return (
    <Modal
      title={t.settings.snippets.agentTitle(mark.agent)}
      width={480}
      guarded
      onClose={onClose}
      onSubmit={onConfirm}
      footer={
        <>
          <Button type="button" variant="ghost" onClick={onClose}>{t.common.cancel}</Button>
          <Button type="submit" variant="primary" icon={run ? Play : undefined}>{run ? t.settings.snippets.run : t.terminal.snippets.insert}</Button>
        </>
      }
    >
      <pre className="export-preview mono agent-command">{marked(snippet.command, true)}</pre>
    </Modal>
  );
}

interface Props {
  host: Host;
  /** Whether several lines can be inserted without the shell running them as they arrive. */
  canInsertLines: () => boolean;
  onSend: (command: string, run: boolean) => void;
  onClose: () => void;
}

/** Snippets for the terminal it opens over: those for its host first, then every other one. */
export function SnippetPalette({ host, canInsertLines, onSend, onClose }: Props) {
  const { ws, toast } = useStore();
  const all = useT();
  const t = all.terminal.snippets;
  const [q, setQ] = useState("");
  const [index, setIndex] = useState(0);
  const [asking, setAsking] = useState<{ snippet: Snippet; mark: AgentMark; run: boolean } | null>(null);
  const listRef = useRef<HTMLDivElement>(null);
  const busy = useRef(false);
  const onTop = useModalLayer();

  const { items, fitting } = useMemo(() => {
    const query = q.trim().toLowerCase();
    const found = ws.snippets.filter((s) => !query || s.name.toLowerCase().includes(query) || s.command.toLowerCase().includes(query));
    const fits = (s: Snippet) => s.vaultId === host.vaultId && isFor(s, host);
    const first = found.filter(fits);
    const rest = found.filter((s) => !fits(s)).sort((a, b) => Number(b.vaultId === host.vaultId) - Number(a.vaultId === host.vaultId));
    return { items: [...first, ...rest], fitting: first.length };
  }, [q, ws.snippets, host]);

  useEffect(() => setIndex(0), [q]);

  useEffect(() => {
    listRef.current?.querySelector(`[data-index="${index}"]`)?.scrollIntoView({ block: "nearest" });
  }, [index]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && !e.isComposing && onTop() && onClose();
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose, onTop]);

  const insertable = (s: Snippet) => !/[\r\n]/.test(s.command) || canInsertLines();

  const choose = async (s: Snippet | undefined, run: boolean) => {
    if (!s || busy.current) return;
    if (!run && !insertable(s)) return toast({ text: t.severalLines, tone: "error" });
    busy.current = true;
    try {
      const mark = await api.snippetMark(s);
      if (mark) setAsking({ snippet: s, mark, run });
      else onSend(s.command, run);
    } catch (e) {
      toast({ text: errorText(e), tone: "error" });
    } finally {
      busy.current = false;
    }
  };

  const confirm = async () => {
    if (!asking || busy.current) return;
    const { snippet, run } = asking;
    busy.current = true;
    try {
      // Inserted, it hasn't run: the mark stays until the person says to run it.
      if (run) await api.snippetAck(snippet);
      onSend(snippet.command, run);
    } catch (e) {
      toast({ text: errorText(e), tone: "error" });
    } finally {
      busy.current = false;
    }
  };

  const row = (s: Snippet, i: number) => {
    const vaultName = s.vaultId === host.vaultId ? null : ws.vaults.find((v) => v.id === s.vaultId)?.name;
    const can = insertable(s);
    return (
      <div key={`${s.vaultId}-${s.id}`} data-index={i} className={`palette-item snippet-item ${i === index ? "active" : ""}`} onMouseMove={() => setIndex(i)}>
        <span className="palette-go-icon"><Code size={14} /></span>
        <div className="item-main">
          <span className="item-title">{s.name}</span>
          <span className="item-sub mono">{marked(s.command, true)}</span>
        </div>
        {vaultName && <span className="chip">{vaultName}</span>}
        {i === index && (
          <div className="snippet-actions">
            <span data-tip={can ? undefined : t.severalLines} data-tip-side="top">
              <Button variant="ghost" size="sm" tabIndex={-1} disabled={!can} onClick={() => void choose(s, false)}>
                {t.insert}
                <CornerDownLeft size={13} className="muted" />
              </Button>
            </span>
            <Button variant="ghost" size="sm" tabIndex={-1} onClick={() => void choose(s, true)}>
              {t.insertRun}
              <span className="snippet-key">
                {comboLabel("Mod")}
                <CornerDownLeft size={13} />
              </span>
            </Button>
          </div>
        )}
      </div>
    );
  };

  // In React's tree it is inside the terminal, which takes the focus on a press and has a menu of its own.
  return (
    <div onMouseDown={(e) => e.stopPropagation()} onContextMenu={(e) => e.stopPropagation()}>
      {asking ? (
        <AgentSnippetDialog snippet={asking.snippet} mark={asking.mark} run={asking.run} onConfirm={() => void confirm()} onClose={() => setAsking(null)} />
      ) : (
        createPortal(
          <div className="modal-backdrop palette-backdrop" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
            <div className="palette snippet-palette" role="dialog" aria-label={all.settings.snippets.title}>
              <div className="palette-input">
                <Search size={16} />
                <input
                  autoFocus
                  value={q}
                  placeholder={t.search}
                  spellCheck={false}
                  onChange={(e) => setQ(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.nativeEvent.isComposing) return;
                    const combo = comboOfEvent(e.nativeEvent);
                    const move = (to: number) => {
                      e.preventDefault();
                      setIndex(Math.max(0, Math.min(items.length - 1, to)));
                    };
                    if (combo === "Down") move(index + 1);
                    else if (combo === "Up") move(index - 1);
                    else if (combo === INSERT || combo === RUN) {
                      // The terminal gets the focus back: without this the same press of Enter would
                      // go on to it and run what was only inserted. A key held down chooses nothing.
                      e.preventDefault();
                      if (!e.repeat) void choose(items[index], combo === RUN);
                    } else if (hit(e.nativeEvent, "snippets")) {
                      e.preventDefault();
                      onClose();
                    }
                  }}
                />
              </div>
              {/* A press on a row leaves the keyboard in the search. */}
              <div className="palette-list" ref={listRef} onMouseDown={(e) => e.preventDefault()}>
                {items.length === 0 && <div className="palette-empty">{ws.snippets.length ? all.app.palette.nothingFound : all.settings.snippets.empty}</div>}
                {fitting > 0 && <div className="palette-section">{host.label}</div>}
                {items.slice(0, fitting).map(row)}
                {items.length > fitting && <div className="palette-section">{t.others}</div>}
                {items.slice(fitting).map((s, i) => row(s, fitting + i))}
              </div>
            </div>
          </div>,
          document.body,
        )
      )}
    </div>
  );
}
