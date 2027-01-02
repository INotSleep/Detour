// A real SSH session from detour-core, driven from an xterm.js terminal.
// Prompts for passwords / passphrases happen inside the terminal like ssh does;
// host key decisions are delegated to the UI (an overlay with buttons).

import type { Terminal } from "@xterm/xterm";
import { api, errorText, isCoreError, trustMore, type SecretKind } from "./api";
import type { SessionStatus } from "./fakeShell";
import type { Host } from "./types";
import { highlightedOutput } from "./highlight";
import { setRecording } from "./recording";
import { tr } from "../i18n";

const C = { reset: "\x1b[0m", dim: "\x1b[2m", red: "\x1b[31m" };

/** `via`: the id of the host on the way whose key it is. */
export type HostKeyQuestion = ({ kind: "unknown"; fingerprint: string } | { kind: "changed"; expected: string; actual: string }) & { via?: string };
/** `trust` for an unknown key, `replace` for a changed one, `cancel` otherwise. */
export type HostKeyAnswer = "trust" | "replace" | "cancel";

/** Sessions of the core this window shows, so one is never shown twice. */
export const shownSessions = new Set<string>();

interface Options {
  /** The user it logs in as (a group's or this person's own login may stand in for the host's), for what it prints. */
  user: string;
  initialCommand?: string;
  /** The fingerprint of the one key of ssh-agent to log in with. */
  agentKey?: string;
  /** A session the core already holds: show it instead of opening one. */
  attach?: string;
  onStatus: (s: SessionStatus) => void;
  onExit: () => void;
  /** A secret the user typed in worked; the UI may offer to save it. */
  onSecret: (kind: SecretKind, value: string) => void;
  askHostKey: (q: HostKeyQuestion) => Promise<HostKeyAnswer>;
  /** Highlight the output (read on every write, so it follows the setting). */
  highlight: () => boolean;
  /** The core's session is up: its id, for showing it again elsewhere; null once it ended. */
  onSession?: (id: string | null) => void;
  /** The session ended while its output was written to this file. */
  onRecorded?: (path: string) => void;
}

const MAX_SECRET_ATTEMPTS = 3;

/** Returns what stops it; `keep` leaves the core's session open, for showing it elsewhere. */
export function runRealSession(term: Terminal, host: Host, opts: Options): (keep?: boolean) => void {
  let disposed = false;
  let mode: "busy" | "live" | "secret" | "failed" = "busy";
  let sessionId: string | null = null;
  let secret: string | null = null;
  let typed: { kind: SecretKind; value: string } | null = null;
  let trust: string | null = null;
  let secretKind: SecretKind = "password";
  let secretPrompt = "";
  let secretBuf = "";
  let attemptsLeft = MAX_SECRET_ATTEMPTS;
  let commandSent = false;
  // Whether the person typed (or pasted) something since the session opened.
  let used = false;
  const output = highlightedOutput(term, opts.highlight);

  const fail = (message: string) => {
    term.write(`${C.red}${message}${C.reset}\r\n${C.dim}${tr().terminal.session.retry}${C.reset}\r\n`);
    mode = "failed";
    opts.onStatus("failed");
  };

  const askSecret = (kind: SecretKind, prompt: string) => {
    secretKind = kind;
    secretPrompt = prompt;
    secretBuf = "";
    mode = "secret";
    term.write(prompt);
  };

  const events = {
    // A pane moved elsewhere still hears its session until it closes: only the new one shows it.
    onData: (bytes: Uint8Array) => void (disposed || output.write(bytes)),
    onClosed: (exitStatus: number | null) => {
      if (sessionId) {
        shownSessions.delete(sessionId);
        const file = setRecording(sessionId, null);
        if (file) opts.onRecorded?.(file);
      }
      sessionId = null;
      if (disposed) return;
      opts.onSession?.(null);
      output.flush();
      // The shell ended, and the person was at it: `exit` and Ctrl+D give the status of the last
      // command, so it says nothing. One that ends before that may have said why on the screen; a
      // lost connection has no status.
      if (exitStatus === 0 || (exitStatus !== null && used)) {
        opts.onStatus("closed");
        opts.onExit();
        return;
      }
      term.write(`\r\n${C.dim}${tr().terminal.session.closed}${C.reset}\r\n`);
      mode = "failed";
      opts.onStatus("closed");
    },
  };

  /** Shows a session the core kept: its recent output, then what follows. */
  const attach = async (id: string) => {
    shownSessions.add(id);
    try {
      await api.sessionAttach(id, events);
      if (disposed) return;
      sessionId = id;
      opts.onSession?.(id);
      mode = "live";
      opts.onStatus("connected");
      // Shown in a tab in the background: the session keeps its size until the tab comes forward.
      if (term.element?.offsetParent) void api.sessionResize(id, term.cols, term.rows);
    } catch (e) {
      shownSessions.delete(id);
      if (!disposed) fail(errorText(e));
    }
  };

  const open = async () => {
    mode = "busy";
    used = false;
    opts.onStatus("connecting");
    try {
      const opened = await api.sessionOpen({ vaultId: host.vaultId, hostId: host.id, secret, trustFingerprint: trust, agentKey: opts.agentKey ?? null, cols: term.cols, rows: term.rows }, events);
      if (disposed) {
        void api.sessionClose(opened.sessionId);
        return;
      }
      sessionId = opened.sessionId;
      opts.onSession?.(opened.sessionId);
      shownSessions.add(opened.sessionId);
      mode = "live";
      attemptsLeft = MAX_SECRET_ATTEMPTS;
      opts.onStatus("connected");
      if (typed) {
        opts.onSecret(typed.kind, typed.value);
        typed = null;
      }
      if (opts.initialCommand && !commandSent) {
        commandSent = true;
        void send(`${opts.initialCommand}\r`);
      }
    } catch (e) {
      if (disposed) return;
      await handleError(e);
    }
  };

  const handleError = async (e: unknown) => {
    if (!isCoreError(e)) return fail(errorText(e));
    switch (e.kind) {
      case "hostKeyUnknown": {
        const answer = await opts.askHostKey({ kind: "unknown", fingerprint: e.fingerprint, via: e.via });
        if (disposed) return;
        if (answer !== "trust") return fail(tr().terminal.session.cancelled);
        trust = trustMore(trust, e.fingerprint);
        return open();
      }
      case "hostKeyChanged": {
        const answer = await opts.askHostKey({ kind: "changed", expected: e.expected, actual: e.actual, via: e.via });
        if (disposed) return;
        if (answer !== "replace") return fail(tr().terminal.session.cancelledKeyChanged);
        await api.hostForgetKey(host.vaultId, e.via ?? host.id);
        // The user just saw the new key: trust it without asking again.
        trust = trustMore(trust, e.actual);
        return open();
      }
      case "needSecret":
        return askSecret(e.secret, e.prompt);
      case "authFailed":
        if (e.secret) {
          attemptsLeft -= 1;
          secret = null;
          if (attemptsLeft > 0) {
            term.write(e.secret === "password" ? "Permission denied, please try again.\r\n" : `${tr().common.errors.wrongPassphrase}.\r\n`);
            return askSecret(e.secret, secretPrompt || (e.secret === "password" ? `${opts.user}@${host.address}'s password: ` : tr().terminal.session.passphrasePrompt));
          }
          attemptsLeft = MAX_SECRET_ATTEMPTS;
          return fail(`${opts.user}@${host.address}: Permission denied`);
        }
        return fail(tr().common.errors.keyRejected);
      case "cancelled":
        return fail(tr().terminal.session.cancelled);
      default:
        return fail(errorText(e));
    }
  };

  // Keystrokes go out one call at a time, in order: separate calls could overtake each other.
  // What is typed while a call is on its way goes with the next one.
  let pending = "";
  let sending = false;
  async function send(d: string) {
    pending += d;
    if (sending) return;
    sending = true;
    while (pending && sessionId) {
      const chunk = pending;
      pending = "";
      await api.sessionInput(sessionId, chunk).catch(() => {});
    }
    pending = "";
    sending = false;
  }

  const data = term.onData((d) => {
    if (mode === "live" && sessionId) {
      // What starts with Esc may be the terminal's own answer to the server (its type, its focus).
      if (!d.startsWith("\x1b")) used = true;
      void send(d);
      return;
    }
    if (mode === "secret") {
      for (const ch of d) {
        if (ch === "\r") {
          term.write("\r\n");
          secret = secretBuf;
          typed = { kind: secretKind, value: secretBuf };
          secretBuf = "";
          void open();
          return;
        }
        if (ch === "\x7f") secretBuf = secretBuf.slice(0, -1);
        else if (ch === "\x03") {
          term.write("^C\r\n");
          secretBuf = "";
          return fail(tr().terminal.session.cancelled);
        } else if (ch >= " ") secretBuf += ch;
      }
      return;
    }
    if (mode === "failed" && d === "\r") {
      term.write("\r\n");
      void open();
    }
  });

  const resize = term.onResize(({ cols, rows }) => {
    if (mode === "live" && sessionId) void api.sessionResize(sessionId, cols, rows);
  });

  if (opts.attach) void attach(opts.attach);
  else {
    term.write(`${C.dim}${opts.user}@${host.address}:${host.port}${C.reset}\r\n`);
    void open();
  }

  return (keep = false) => {
    disposed = true;
    output.flush();
    data.dispose();
    resize.dispose();
    if (sessionId) {
      shownSessions.delete(sessionId);
      if (!keep) void api.sessionClose(sessionId);
    }
  };
}
