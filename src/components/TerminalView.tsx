import { useCallback, useEffect, useRef, useState } from "react";
import { Terminal, type IMarker } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import { SearchAddon } from "@xterm/addon-search";
import "@xterm/xterm/css/xterm.css";
import { AppWindow, ChevronDown, ChevronUp, CircleDot, CircleStop, ClipboardPaste, Code, Columns2, Copy, FileDown, FolderOpen, Rows2, Search, ShieldAlert, ShieldQuestion, X } from "lucide-react";
import type { Host } from "../lib/types";
import { terminalColors } from "../lib/themes";
import { runFakeSession, type SessionSecret, type SessionStatus } from "../lib/fakeShell";
import { terminalFont } from "../lib/fonts";
import { runRealSession, type HostKeyAnswer, type HostKeyQuestion } from "../lib/realSession";
import { api, errorText, type SecretKind } from "../lib/api";
import { mockSecrets } from "../lib/mockData";
import { shortcutKey, useStore } from "../lib/store";
import { comboLabel, hit, keysOf } from "../lib/shortcuts";
import { movingPanes, paneSession, type Side, type SplitDir } from "../lib/panes";
import { loginUser } from "../lib/groups";
import { fileName, joinLines, outputName, setRecording, shownText, terminalText, useRecordings } from "../lib/recording";
import { tr, useT } from "../i18n";
import { Button, IconButton, Modal, useSettled } from "./ui";
import { SnippetPalette } from "./SnippetPalette";

export type { SplitDir };
/** What a split opens: a terminal to the same host, to one chosen, or a file browser of the same host. */
export type SplitWith = "same" | "other" | "files";

interface Props {
  host: Host;
  active: boolean;
  initialCommand?: string;
  /** The fingerprint of the one key of ssh-agent to log in with. */
  agentKey?: string;
  /** A session the core already holds, shown instead of opening one. */
  attach?: string;
  onStatus: (s: SessionStatus) => void;
  onExit: () => void;
  /** The pane this terminal is, for showing its session again when the pane moves. */
  paneId?: string;
  /** Splits the pane, opening another session beside or below. */
  onSplit?: (dir: SplitDir, how: SplitWith) => void;
  /** Focus goes to the pane on that side. */
  onMoveFocus?: (side: Side) => void;
  /** Takes the pane out into a tab of its own. */
  onDetach?: () => void;
  /** Closes this pane of a split, the others staying. */
  onClosePane?: () => void;
  /** Keys typed here go to this pane. */
  onFocus?: () => void;
}

type Question = HostKeyQuestion & { answer: (a: HostKeyAnswer) => void };

const SEARCH_COLORS = {
  matchBackground: "#7a8cff55",
  activeMatchBackground: "#e5a54b",
  matchOverviewRuler: "#7a8cff",
  activeMatchColorOverviewRuler: "#e5a54b",
};

export function TerminalView({ host, paneId, active, initialCommand, agentKey, attach, onStatus, onExit, onSplit, onMoveFocus, onDetach, onClosePane, onFocus }: Props) {
  const { settings, themes, ws, update, toast, applyTeamView } = useStore();
  const hostRef = useRef<HTMLDivElement>(null);
  const termRef = useRef<Terminal | null>(null);
  const fitRef = useRef<FitAddon | null>(null);
  const searchRef = useRef<SearchAddon | null>(null);
  const [question, setQuestion] = useState<Question | null>(null);
  const [searching, setSearching] = useState(false);
  const [menu, setMenu] = useState<{ x: number; y: number } | null>(null);
  // A link the server wrote (OSC 8) that was clicked: opened only once the person says so.
  const [link, setLink] = useState<string | null>(null);
  // The core's session, while it is up (in the demo the pane): what can be recorded.
  const [session, setSession] = useState<string | null>(null);
  const [snippets, setSnippets] = useState(false);
  const recordings = useRecordings();
  /** Where the demo's recording began. */
  const demoFrom = useRef<IMarker | undefined>(undefined);
  const cb = useRef({ onStatus, onExit, onSplit, onMoveFocus, session, clipboard: settings.clipboard, highlight: settings.highlight });
  cb.current = { onStatus, onExit, onSplit, onMoveFocus, session, clipboard: settings.clipboard, highlight: settings.highlight };

  const copySelection = async () => {
    const term = termRef.current;
    const text = term && visibleSelection(term);
    if (!term || !text) return false;
    await api.clipboardWrite(text);
    term.clearSelection();
    return true;
  };

  const paste = async () => {
    const text = pasteable((await api.clipboardRead()) ?? "");
    if (text) termRef.current?.paste(text);
    termRef.current?.focus();
  };

  const closeSnippets = useCallback(() => {
    setSnippets(false);
    termRef.current?.focus();
  }, []);

  // Without a session what is typed answers a password prompt or connects again: no snippet goes there.
  useEffect(() => {
    if (!snippets || (session && active)) return;
    // Ended under the list: Enter connects again, so the terminal needs the keyboard.
    if (active) closeSnippets();
    else setSnippets(false);
  }, [snippets, session, active, closeSnippets]);

  const sendSnippet = (command: string, run: boolean) => {
    const term = termRef.current;
    // It may have ended, or been opened again, while an answer was on its way.
    if (!term || !session || cb.current.session !== session) return;
    term.paste(pasteable(command));
    if (run) term.input("\r");
    closeSnippets();
  };

  const saveOutput = async () => {
    const term = termRef.current;
    if (!term) return;
    try {
      const path = await api.pickOutputPath(outputName(host.label));
      if (!path) return;
      await api.writeTextFile(path, terminalText(term));
      toast({ text: tr().terminal.record.saved(fileName(path)), tone: "success" });
    } catch (e) {
      toast({ text: errorText(e), tone: "error" });
    } finally {
      term.focus();
    }
  };

  const record = async () => {
    const term = termRef.current;
    if (!term || !session) return;
    try {
      const path = await api.pickOutputPath(outputName(host.label));
      if (!path) return;
      if (api.usesCore(host.vaultId)) await api.sessionRecord(session, path);
      else {
        demoFrom.current = term.registerMarker(0);
        setRecording(session, path);
      }
    } catch (e) {
      toast({ text: errorText(e), tone: "error" });
    } finally {
      term.focus();
    }
  };

  const stopRecording = async () => {
    const path = session && recordings.get(session);
    if (!path) return;
    try {
      if (api.usesCore(host.vaultId)) await api.sessionRecord(session, null);
      else {
        await api.writeTextFile(path, terminalText(termRef.current!, Math.max(demoFrom.current?.line ?? 0, 0)));
        setRecording(session, null);
      }
      toast({ text: tr().terminal.record.saved(fileName(path)), tone: "success" });
    } catch (e) {
      toast({ text: errorText(e), tone: "error" });
    }
  };

  useEffect(() => {
    const term = new Terminal({
      fontFamily: terminalFont(settings.fontFamily),
      fontSize: settings.fontSize,
      lineHeight: 1.25,
      cursorBlink: true,
      scrollback: settings.scrollback,
      // Search highlights use decorations.
      allowProposedApi: true,
      theme: terminalColors(themes.terminal),
      // Links a server writes go to the browser only when they are web links, and after asking.
      linkHandler: {
        allowNonHttpProtocols: false,
        activate: (_e, uri) => {
          if (/^https?:\/\/[^\s]+$/i.test(uri) && !/[\p{Cc}\p{Cf}]/u.test(uri)) setLink(uri);
        },
      },
    });
    const fit = new FitAddon();
    const search = new SearchAddon();
    term.loadAddon(fit);
    term.loadAddon(search);
    term.open(hostRef.current!);
    // A terminal of a tab in the background has no size yet: it fits when the tab comes forward.
    if (hostRef.current!.clientWidth) fit.fit();
    termRef.current = term;
    fitRef.current = fit;
    searchRef.current = search;

    // The copy and paste shortcuts (Ctrl+Shift+C and V) work either way. As in a system
    // terminal, Ctrl+C also copies a selection (and interrupts without one) and Ctrl+V pastes;
    // as in Termius, those two go to the server.
    term.attachCustomKeyEventHandler((e) => {
      if (e.type !== "keydown") return true;
      const take = (run: () => void) => {
        // Stops the browser's own paste too, or the text would arrive twice.
        e.preventDefault();
        run();
        return false;
      };
      const ssh = cb.current.clipboard === "ssh";
      const plain = (e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey;
      if (hit(e, "copy") || (ssh && plain && shortcutKey(e) === "c" && term.hasSelection())) return take(() => void copySelection());
      if (hit(e, "paste") || (ssh && plain && shortcutKey(e) === "v")) return take(() => void paste());
      if (hit(e, "find")) return take(() => setSearching(true));
      if (hit(e, "snippets")) return take(() => cb.current.session && setSnippets(true));
      const split = cb.current.onSplit;
      if (split && hit(e, "splitRight")) return take(() => split("row", "same"));
      if (split && hit(e, "splitDown")) return take(() => split("col", "same"));
      if (split && hit(e, "splitSftp")) return take(() => split("row", "files"));
      const focus = cb.current.onMoveFocus;
      if (focus) {
        for (const [id, side] of [["focusLeft", "left"], ["focusRight", "right"], ["focusUp", "top"], ["focusDown", "bottom"]] as const) {
          if (hit(e, id)) return take(() => focus(side));
        }
      }
      return true;
    });

    const key = host.auth.type === "key" ? ws.keys.find((k) => k.id === (host.auth as { keyId: string }).keyId) : undefined;

    // Offer to keep a secret the user typed in, once it proved correct.
    const offerSave = (kind: SecretKind, value: string) => {
      const t = tr();
      toast({
        text: kind === "password" ? t.terminal.offerSave.password(host.label) : t.terminal.offerSave.passphrase(key?.name ?? ""),
        duration: 15000,
        action: {
          label: t.common.save,
          run: async () => {
            try {
              await api.secretSave(host, kind, value);
              // In a team the secret may have gone to your own login rather than the shared one: ask the core.
              if (host.access !== undefined && api.real) applyTeamView(await api.teamSync(host.vaultId));
              else update((w) =>
                kind === "password"
                  ? { ...w, hosts: w.hosts.map((h) => (h.id === host.id ? { ...h, hasPassword: true } : h)) }
                  : { ...w, keys: w.keys.map((k) => (k.id === key?.id ? { ...k, passphraseSaved: true } : k)) },
              );
              toast({ text: tr().terminal.offerSave.saved, tone: "success" });
              termRef.current?.focus();
            } catch (e) {
              toast({ text: errorText(e), tone: "error" });
            }
          },
        },
      });
    };

    let stop: (keep?: boolean) => void;
    // Shown as `user@address` while connecting: the user it logs in as.
    const shown = { ...host, user: loginUser(ws, host) };
    if (api.usesCore(host.vaultId)) {
      stop = runRealSession(term, host, {
        user: shown.user,
        initialCommand,
        agentKey,
        attach,
        onStatus: (s) => {
          cb.current.onStatus(s);
          // A session shown again was connected earlier.
          if (s === "connected" && !attach) update((w) => ({ ...w, hosts: w.hosts.map((h) => (h.id === host.id ? { ...h, lastConnected: Date.now() } : h)) }));
        },
        onExit: () => cb.current.onExit(),
        onSecret: offerSave,
        highlight: () => cb.current.highlight,
        onSession: (id) => {
          setSession(id);
          if (paneId && id) paneSession.set(paneId, id);
        },
        onRecorded: (path) => toast({ text: tr().terminal.record.saved(fileName(path)), tone: "success" }),
        askHostKey: (q) => new Promise<HostKeyAnswer>((resolve) => setQuestion({ ...q, answer: (a) => { setQuestion(null); term.focus(); resolve(a); } })),
      });
    } else {
      const secret: SessionSecret | undefined =
        host.auth.type === "password"
          ? { kind: "password", prompt: `${shown.user}@${host.address}'s password: `, saved: mockSecrets.hostPasswords.get(host.id) }
          : key?.hasPassphrase
            ? { kind: "passphrase", prompt: `Enter passphrase for key '${key.name}': `, saved: mockSecrets.keyPassphrases.get(key.id) }
            : undefined;
      stop = runFakeSession(term, shown, {
        initialCommand,
        secret,
        onStatus: (s) => {
          cb.current.onStatus(s);
          setSession(s === "connected" && paneId ? paneId : null);
          if (s !== "connected" && paneId) setRecording(paneId, null);
        },
        onExit: () => cb.current.onExit(),
        onSecret: (value) => secret && offerSave(secret.kind, value),
        highlight: () => cb.current.highlight,
      });
    }

    // Fitting rewraps the whole scrollback and tells the server, which redraws: once the
    // size settles, not on every frame of the sidebar folding or of a window drag.
    let settle: ReturnType<typeof setTimeout> | undefined;
    const ro = new ResizeObserver(() => {
      clearTimeout(settle);
      settle = setTimeout(() => hostRef.current?.offsetParent && fit.fit(), 90);
    });
    ro.observe(hostRef.current!);

    return () => {
      clearTimeout(settle);
      // A pane on its way elsewhere leaves the session open for its new place.
      stop(!!paneId && movingPanes.delete(paneId));
      if (paneId) paneSession.delete(paneId);
      ro.disconnect();
      term.dispose();
    };
    // A session is bound to the host it was opened with.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    const term = termRef.current;
    if (!term) return;
    term.options.fontSize = settings.fontSize;
    term.options.fontFamily = terminalFont(settings.fontFamily);
    term.options.scrollback = settings.scrollback;
    term.options.theme = terminalColors(themes.terminal);
    // A hidden terminal has no size: fitting it would shrink it (and tell the server so).
    // It fits again when its tab comes forward.
    if (hostRef.current?.clientWidth) fitRef.current?.fit();
    term.refresh(0, term.rows - 1);
  }, [settings.fontSize, settings.fontFamily, settings.scrollback, themes.terminal]);

  useEffect(() => {
    if (!active) return;
    requestAnimationFrame(() => {
      fitRef.current?.fit();
      // A hidden terminal doesn't draw: what changed meanwhile (a new theme) shows now.
      const term = termRef.current;
      term?.refresh(0, term.rows - 1);
      term?.focus();
    });
  }, [active]);

  const onContextMenu = async (e: React.MouseEvent) => {
    e.preventDefault();
    // With Ctrl the menu opens either way, as in PuTTY.
    if (cb.current.clipboard === "ssh" && !(e.ctrlKey || e.metaKey)) {
      // As in Windows Terminal and PuTTY: copy a selection, otherwise paste.
      if (!(await copySelection())) await paste();
      return;
    }
    setMenu({ x: e.clientX, y: e.clientY });
  };

  return (
    <div className="terminal" onMouseDown={() => { termRef.current?.focus(); onFocus?.(); }} onFocusCapture={onFocus} onContextMenu={(e) => void onContextMenu(e)}>
      <div className="terminal-inner" ref={hostRef} />
      {searching && searchRef.current && (
        <SearchBar
          search={searchRef.current}
          onClose={() => {
            searchRef.current?.clearDecorations();
            setSearching(false);
            termRef.current?.focus();
          }}
        />
      )}
      {menu && (
        <TerminalMenu
          at={menu}
          canCopy={!!termRef.current?.hasSelection()}
          canSplit={!!onSplit}
          shortcuts={settings.clipboard === "ssh" ? [comboLabel("Mod+C"), comboLabel("Mod+V")] : [keysOf("copy"), keysOf("paste")]}
          onClose={() => {
            setMenu(null);
            termRef.current?.focus();
          }}
          onCopy={() => void copySelection()}
          onPaste={() => void paste()}
          onSearch={() => setSearching(true)}
          onSnippets={session ? () => setSnippets(true) : undefined}
          onSave={() => void saveOutput()}
          onRecord={session ? () => void (recordings.has(session) ? stopRecording() : record()) : undefined}
          recording={!!session && recordings.has(session)}
          onSplit={(dir, how) => onSplit?.(dir, how)}
          onDetach={onDetach}
          onClosePane={onClosePane}
        />
      )}
      {snippets && session && active && (
        <SnippetPalette host={host} canInsertLines={() => !!termRef.current?.modes.bracketedPasteMode} onSend={sendSnippet} onClose={closeSnippets} />
      )}
      {question && <HostKeyCard host={ws.hosts.find((h) => h.id === question.via) ?? host} question={question} active={active} />}
      {link && (
        <Modal
          title={tr().terminal.link.title}
          onClose={() => setLink(null)}
          onSubmit={() => {
            setLink(null);
            void api.openWebLink(link).catch((e) => toast({ text: errorText(e), tone: "error" }));
          }}
          footer={
            <>
              <Button type="button" variant="ghost" onClick={() => setLink(null)}>{tr().common.cancel}</Button>
              <Button type="submit" variant="primary">{tr().terminal.link.open}</Button>
            </>
          }
        >
          <div className="modal-text mono link-preview">{link}</div>
        </Modal>
      )}
    </div>
  );
}

/**
 * What is selected, as it shows: text the server hid (SGR 8, concealed) is copied as spaces,
 * not as what it hides. A selection without hidden text is the terminal's own.
 */
function visibleSelection(term: Terminal): string {
  const text = term.getSelection();
  const at = term.getSelectionPosition();
  if (!text || !at) return text;
  const buf = term.buffer.active;
  const lines: { text: string; wrapped: boolean }[] = [];
  let hidden = false;
  for (let y = at.start.y; y <= at.end.y; y++) {
    const line = buf.getLine(y);
    if (!line) continue;
    const from = y === at.start.y ? at.start.x : 0;
    const to = y === at.end.y ? at.end.x : term.cols;
    const shown = shownText(term, line, from, to);
    hidden ||= shown.hidden;
    lines.push({ text: shown.text, wrapped: line.isWrapped });
  }
  return hidden ? joinLines(lines) : text;
}

/** On the tab and the pane of a session whose output is written to a file. */
export function RecordingMark() {
  const t = useT();
  return (
    <span className="rec-mark" role="img" aria-label={t.terminal.record.on} title={t.terminal.record.on}>
      <CircleDot size={13} />
    </span>
  );
}

/**
 * Text to paste into a terminal without control characters other than tabs and line breaks:
 * an escape (the end of a bracketed paste among them) or a control key in it would act on
 * the terminal or the program in it instead of being typed.
 */
function pasteable(text: string): string {
  return text.replace(/\x1b\[20[01]~/g, "").replace(/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f-\u009f]/g, "");
}

/** Find in the terminal's output: Enter for the next match, Shift+Enter for the previous one. */
function SearchBar({ search, onClose }: { search: SearchAddon; onClose: () => void }) {
  const [query, setQuery] = useState("");
  const [result, setResult] = useState<{ index: number; count: number } | null>(null);
  const t = useT();
  const s = t.terminal.search;

  useEffect(() => {
    const sub = search.onDidChangeResults((r) => setResult(r.resultCount ? { index: r.resultIndex, count: r.resultCount } : null));
    return () => sub.dispose();
  }, [search]);

  const find = (forward: boolean, q = query) => {
    if (!q) {
      search.clearDecorations();
      setResult(null);
      return;
    }
    const opts = { decorations: SEARCH_COLORS };
    if (forward) search.findNext(q, opts);
    else search.findPrevious(q, opts);
  };

  return (
    <div className="term-search" onMouseDown={(e) => e.stopPropagation()}>
      <Search size={14} className="muted" />
      <input
        className="term-search-input"
        autoFocus
        value={query}
        placeholder={s.placeholder}
        spellCheck={false}
        onChange={(e) => {
          setQuery(e.target.value);
          find(true, e.target.value);
        }}
        onKeyDown={(e) => {
          e.stopPropagation();
          if (e.key === "Escape") onClose();
          if (e.key === "Enter") find(!e.shiftKey);
        }}
      />
      <span className={`term-search-count ${query && !result ? "err-text" : ""}`}>{query ? (result ? s.count(result.index + 1, result.count) : s.none) : ""}</span>
      <IconButton icon={ChevronUp} label={s.prev} disabled={!result} onClick={() => find(false)} />
      <IconButton icon={ChevronDown} label={s.next} disabled={!result} onClick={() => find(true)} />
      <IconButton icon={X} label={s.close} onClick={onClose} />
    </div>
  );
}

function TerminalMenu({
  at,
  canCopy,
  canSplit,
  shortcuts,
  onClose,
  onCopy,
  onPaste,
  onSearch,
  onSnippets,
  onSave,
  onRecord,
  recording,
  onSplit,
  onDetach,
  onClosePane,
}: {
  at: { x: number; y: number };
  canCopy: boolean;
  canSplit: boolean;
  /** How copying and pasting are typed, to show beside them. */
  shortcuts: [string, string];
  onClose: () => void;
  onCopy: () => void;
  onPaste: () => void;
  onSearch: () => void;
  /** Opens the list of snippets; absent without a session. */
  onSnippets?: () => void;
  onSave: () => void;
  /** Starts writing the output to a file, or ends it; absent without a session. */
  onRecord?: () => void;
  recording: boolean;
  onSplit: (dir: SplitDir, how: SplitWith) => void;
  onDetach?: () => void;
  onClosePane?: () => void;
}) {
  const t = useT();
  const ref = useRef<HTMLDivElement>(null);
  const [pos, setPos] = useState(at);
  useEffect(() => {
    // Its full size: on screen it is still growing as it opens.
    const m = ref.current;
    if (m) setPos({ x: Math.min(at.x, window.innerWidth - m.offsetWidth - 8), y: Math.min(at.y, window.innerHeight - m.offsetHeight - 8) });
    const close = (e: MouseEvent) => !ref.current?.contains(e.target as Node) && onClose();
    const key = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("mousedown", close);
    window.addEventListener("keydown", key);
    return () => {
      window.removeEventListener("mousedown", close);
      window.removeEventListener("keydown", key);
    };
  }, [at, onClose]);

  const item = (label: string, Icon: typeof Copy, hint: string, run: () => void, disabled = false) => (
    <button
      role="menuitem"
      disabled={disabled}
      onClick={() => {
        onClose();
        run();
      }}
    >
      <Icon size={14} />
      <span>{label}</span>
      <span className="menu-hint">{hint}</span>
    </button>
  );

  return (
    <div ref={ref} className="menu term-menu" role="menu" style={{ top: pos.y, left: pos.x }} onMouseDown={(e) => e.stopPropagation()}>
      {item(t.common.copy, Copy, shortcuts[0], onCopy, !canCopy)}
      {item(t.common.paste, ClipboardPaste, shortcuts[1], onPaste)}
      {item(t.terminal.menu.find, Search, keysOf("find"), onSearch)}
      {onSnippets && item(t.app.section.snippets, Code, keysOf("snippets"), onSnippets)}
      <div className="menu-sep" />
      {item(t.terminal.menu.saveOutput, FileDown, "", onSave)}
      {onRecord && item(recording ? t.terminal.menu.stopRecording : t.terminal.menu.record, recording ? CircleStop : CircleDot, "", onRecord)}
      {canSplit && (
        <>
          <div className="menu-sep" />
          {item(t.terminal.menu.splitRight, Columns2, keysOf("splitRight"), () => onSplit("row", "same"))}
          {item(t.terminal.menu.splitDown, Rows2, keysOf("splitDown"), () => onSplit("col", "same"))}
          {item(t.terminal.menu.splitRightWith, Columns2, "", () => onSplit("row", "other"))}
          {item(t.terminal.menu.splitDownWith, Rows2, "", () => onSplit("col", "other"))}
          {item(t.terminal.menu.sftpRight, FolderOpen, keysOf("splitSftp"), () => onSplit("row", "files"))}
          {item(t.terminal.menu.sftpDown, FolderOpen, "", () => onSplit("col", "files"))}
        </>
      )}
      {(onDetach || onClosePane) && <div className="menu-sep" />}
      {onDetach && item(t.terminal.menu.toTab, AppWindow, "", onDetach)}
      {onClosePane && item(t.terminal.menu.closePane, X, keysOf("closeTab"), onClosePane)}
    </div>
  );
}

/**
 * A server's key to trust or not. Keys answer it only in this card, when its terminal is the
 * one in front and the card has the focus: never a key typed in another terminal or tab.
 */
function HostKeyCard({ host, question, active }: { host: Host; question: Question; active: boolean }) {
  const t = useT();
  const k = t.terminal.hostKey;
  const changed = question.kind === "changed";
  const settled = useSettled();
  const safe = useRef<HTMLButtonElement>(null);
  const primary = useRef<HTMLButtonElement>(null);
  // In front, the card takes the focus: Enter is its default answer, Esc backs out.
  useEffect(() => {
    if (active && settled) (changed ? safe : primary).current?.focus();
  }, [active, changed, settled]);

  return (
    <div className="hostkey-backdrop" onMouseDown={(e) => e.stopPropagation()}>
      <div
        className={`hostkey-card ${changed ? "danger" : ""}`}
        role="alertdialog"
        aria-label={k.label}
        onKeyDown={(e) => {
          if (e.key !== "Escape") return;
          e.stopPropagation();
          question.answer("cancel");
        }}
      >
        <div className="hostkey-head">
          {changed ? <ShieldAlert size={20} /> : <ShieldQuestion size={20} />}
          <h2>{changed ? k.changed : k.unknown}</h2>
        </div>
        <div className="hostkey-host mono">{question.via ? `${host.label} · ` : ""}{host.address}:{host.port}</div>
        {question.kind === "unknown" ? (
          <dl className="hostkey-fp">
            <dt>{k.fingerprint}</dt>
            <dd className="mono">{question.fingerprint}</dd>
          </dl>
        ) : (
          <dl className="hostkey-fp">
            <dt>{k.was}</dt>
            <dd className="mono">{question.expected}</dd>
            <dt>{k.now}</dt>
            <dd className="mono">{question.actual}</dd>
          </dl>
        )}
        <div className="hostkey-actions">
          {changed ? (
            <>
              <Button variant="ghost" className="danger-text" disabled={!settled} onClick={() => question.answer("replace")}>{k.replace}</Button>
              <Button variant="primary" ref={safe} onClick={() => question.answer("cancel")}>{k.stop}</Button>
            </>
          ) : (
            <>
              <Button variant="ghost" onClick={() => question.answer("cancel")}>{t.common.cancel}</Button>
              <Button variant="primary" ref={primary} disabled={!settled} onClick={() => question.answer("trust")}>{k.trust}</Button>
            </>
          )}
        </div>
      </div>
    </div>
  );
}
