import { useEffect, useReducer, useRef } from "react";
import { FolderOpen, X } from "lucide-react";
import type { SessionStatus } from "../lib/fakeShell";
import { useStore } from "../lib/store";
import { hit, keysOf } from "../lib/shortcuts";
import { MAX_PANES, paneSession, panes as panesOf, place, resize, sharesAt, type Layout, type Side, type SplitDir } from "../lib/panes";
import { useT } from "../i18n";
import { RecordingMark, TerminalView, type SplitWith } from "./TerminalView";
import { FilesView } from "./FilesView";
import { AgentRuns } from "./Agents";
import { IconButton } from "./ui";
import { useRecordings } from "../lib/recording";

interface Props {
  layout: Layout;
  focused: string;
  active: boolean;
  /** The AI agent whose session it is: what it runs shows under the terminal. */
  agent?: string;
  agentSession?: string;
  onLayout: (fn: (l: Layout) => Layout) => void;
  onFocus: (paneId: string) => void;
  /** The status of the pane with focus. */
  onStatus: (s: SessionStatus) => void;
  onSplit: (paneId: string, dir: SplitDir, how: SplitWith) => void;
  onClosePane: (paneId: string) => void;
  onMoveFocus: (paneId: string, side: Side) => void;
  /** Takes the pane out into a tab of its own. */
  onDetach: (paneId: string) => void;
  /** A file browser waiting for a host opens this one. */
  onPickHost: (paneId: string, hostId: string) => void;
}

const FOCUS_KEYS = [["focusLeft", "left"], ["focusRight", "right"], ["focusUp", "top"], ["focusDown", "bottom"]] as const;

/** A tab: one terminal or file browser, or several split any way, each pane to its own host. */
export function TerminalTab({ layout, focused, active, agent, agentSession, onLayout, onFocus, onStatus, onSplit, onClosePane, onMoveFocus, onDetach, onPickHost }: Props) {
  const { ws } = useStore();
  const t = useT();
  const recordings = useRecordings();
  const statuses = useRef(new Map<string, SessionStatus>());
  // Pane labels show each pane's status: drawn again when one changes.
  const [, redraw] = useReducer((n: number) => n + 1, 0);
  const box = useRef<HTMLDivElement>(null);
  const { panes, dividers } = place(layout);
  const many = panes.length > 1;
  // In a split each pane says where it is connected and can be closed on its own.
  const labelled = many;
  const canSplit = panes.length < MAX_PANES;

  const report = () => onStatus(statuses.current.get(focused) ?? "connecting");
  useEffect(report, [focused]); // eslint-disable-line react-hooks/exhaustive-deps

  // A pane whose host was deleted goes.
  const gone = panes.filter((p) => p.pane.hostId !== null && !ws.hosts.some((h) => h.id === p.pane.hostId)).map((p) => p.pane.id);
  useEffect(() => {
    for (const id of gone) onClosePane(id);
  }, [gone.join()]); // eslint-disable-line react-hooks/exhaustive-deps

  const drag = (d: (typeof dividers)[number], e: React.MouseEvent) => {
    e.preventDefault();
    const rect = box.current!.getBoundingClientRect();
    const total = d.dir === "row" ? rect.width * d.node.w : rect.height * d.node.h;
    const start = d.dir === "row" ? e.clientX : e.clientY;
    const shares = sharesAt(layout, d.path);
    const [a, b] = [shares[d.index]!, shares[d.index + 1]!];
    const min = Math.min(120 / total, (a + b) / 2);
    const move = (ev: MouseEvent) => {
      const delta = ((d.dir === "row" ? ev.clientX : ev.clientY) - start) / total;
      onLayout((l) => resize(l, d.path, d.index, Math.min(Math.max(a + delta, min), a + b - min)));
    };
    const up = () => {
      window.removeEventListener("mousemove", move);
      window.removeEventListener("mouseup", up);
      document.body.classList.remove("resizing", `resizing-${d.dir}`);
    };
    document.body.classList.add("resizing", `resizing-${d.dir}`);
    window.addEventListener("mousemove", move);
    window.addEventListener("mouseup", up);
  };

  const pct = (v: number) => `${v * 100}%`;
  return (
    <>
      <div className="term-panes" ref={box} data-tab-panes>
        {panes.map(({ pane: p, rect }) => {
          const host = p.hostId === null ? null : ws.hosts.find((h) => h.id === p.hostId);
          const files = p.kind === "files";
          if (host === undefined || (!files && !host)) return null;
          const status = (s: SessionStatus) => {
            statuses.current.set(p.id, s);
            if (p.id === focused) report();
            if (labelled) redraw();
          };
          // A file browser has no terminal to catch the keys of a split: they are caught here.
          const filesKey = (e: React.KeyboardEvent) => {
            if ((e.target as HTMLElement).closest("input, textarea")) return;
            const take = (run: () => void) => {
              e.preventDefault();
              e.stopPropagation();
              run();
            };
            if (canSplit && host && hit(e.nativeEvent, "splitRight")) return take(() => onSplit(p.id, "row", "same"));
            if (canSplit && host && hit(e.nativeEvent, "splitDown")) return take(() => onSplit(p.id, "col", "same"));
            if (canSplit && host && hit(e.nativeEvent, "splitSftp")) return take(() => onSplit(p.id, "row", "files"));
            for (const [id, side] of FOCUS_KEYS) if (hit(e.nativeEvent, id)) return take(() => onMoveFocus(p.id, side));
          };
          return (
            <div
              key={p.id}
              className={`term-pane ${files ? "files-in-pane" : ""} ${many && focused === p.id ? "focused" : ""} ${labelled ? "labelled" : ""}`}
              data-pane={p.id}
              style={{ left: pct(rect.x), top: pct(rect.y), width: pct(rect.w), height: pct(rect.h) }}
              onMouseDownCapture={files ? () => focused !== p.id && onFocus(p.id) : undefined}
              onFocusCapture={files ? () => focused !== p.id && onFocus(p.id) : undefined}
              onKeyDown={files ? filesKey : undefined}
            >
              {labelled && (
                <div className="term-pane-host" onMouseDown={() => focused !== p.id && onFocus(p.id)}>
                  <span className={`session-dot ${statuses.current.get(p.id) ?? "connecting"}`} />
                  {files && <FolderOpen size={12} />}
                  {recordings.has(paneSession.get(p.id) ?? p.id) && <RecordingMark />}
                  <span className="ellipsis grow">{host?.label ?? t.app.sftp}</span>
                  <IconButton
                    icon={X}
                    size={12}
                    className="term-pane-close"
                    label={focused === p.id && active ? `${t.terminal.menu.closePane} · ${keysOf("closeTab")}` : t.terminal.menu.closePane}
                    tipSide="left"
                    onMouseDown={(e) => e.stopPropagation()}
                    onClick={() => onClosePane(p.id)}
                  />
                </div>
              )}
              <div className="term-pane-body">
                {files ? (
                  <FilesView
                    host={host}
                    inPane={many}
                    active={active && focused === p.id}
                    onStatus={status}
                    onClose={() => onClosePane(p.id)}
                    onPickHost={(hostId) => onPickHost(p.id, hostId)}
                  />
                ) : (
                  <TerminalView
                    host={host!}
                    paneId={p.id}
                    active={active && focused === p.id}
                    initialCommand={p.command}
                    agentKey={p.agentKey}
                    attach={p.attach}
                    onStatus={status}
                    onExit={() => onClosePane(p.id)}
                    onSplit={canSplit ? (d, how) => onSplit(p.id, d, how) : undefined}
                    onMoveFocus={(side) => onMoveFocus(p.id, side)}
                    onDetach={many ? () => onDetach(p.id) : undefined}
                    onClosePane={many ? () => onClosePane(p.id) : undefined}
                    onFocus={() => focused !== p.id && onFocus(p.id)}
                  />
                )}
              </div>
            </div>
          );
        })}
        {dividers.map((d) => (
          <div
            key={`${d.path.join(".")}:${d.index}`}
            className={`term-divider ${d.dir}`}
            style={{ left: pct(d.x), top: pct(d.y), ...(d.dir === "row" ? { height: pct(d.h) } : { width: pct(d.w) }) }}
            onMouseDown={(e) => drag(d, e)}
          />
        ))}
      </div>
      {agent && agentSession && <AgentRuns sessionId={agentSession} agent={agent} />}
    </>
  );
}

export const paneCount = (l: Layout) => panesOf(l).length;
