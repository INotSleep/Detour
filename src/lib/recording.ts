// Which sessions are being written to a file, and what a terminal holds as text.

import { useSyncExternalStore } from "react";
import type { IBufferLine, Terminal } from "@xterm/xterm";

/** The file of each session being recorded, by the core's session (in the demo by the pane). */
let files: ReadonlyMap<string, string> = new Map();
const listeners = new Set<() => void>();

/** `path` is null when the recording ended. Returns the file it went to until now. */
export function setRecording(session: string, path: string | null): string | undefined {
  const was = files.get(session);
  if (was === (path ?? undefined)) return was;
  const next = new Map(files);
  if (path) next.set(session, path);
  else next.delete(session);
  files = next;
  listeners.forEach((l) => l());
  return was;
}

export function useRecordings(): ReadonlyMap<string, string> {
  return useSyncExternalStore((l) => {
    listeners.add(l);
    return () => listeners.delete(l);
  }, () => files);
}

export const fileName = (path: string) => path.split(/[\\/]/).pop() ?? path;

/** A name for a host's file: `web-1 2026-12-30 14-03.txt`, in this computer's time. */
export function outputName(host: string, at = new Date()): string {
  const two = (n: number) => String(n).padStart(2, "0");
  return `${host} ${at.getFullYear()}-${two(at.getMonth() + 1)}-${two(at.getDate())} ${two(at.getHours())}-${two(at.getMinutes())}.txt`;
}

/** Columns `from` to `to` of a line as they show: text the server hid (SGR 8, concealed) as spaces. */
export function shownText(term: Terminal, line: IBufferLine, from = 0, to = term.cols): { text: string; hidden: boolean } {
  const cell = term.buffer.active.getNullCell();
  let text = "";
  let hidden = false;
  for (let x = from; x < to; x++) {
    if (!line.getCell(x, cell) || cell.getWidth() === 0) continue;
    if (cell.isInvisible()) hidden = true;
    text += cell.isInvisible() ? " ".repeat(cell.getWidth()) : cell.getChars() || " ";
  }
  return { text, hidden };
}

/** Joins lines of the screen: a wrapped one goes on the one before it, others end without trailing spaces. */
export function joinLines(lines: { text: string; wrapped: boolean }[]): string {
  const out: string[] = [];
  for (const l of lines) {
    if (l.wrapped && out.length) out[out.length - 1] += l.text;
    else out.push(l.text);
  }
  return out.map((l) => l.trimEnd()).join("\n").trimEnd();
}

/** Everything a terminal holds from a line on, a full-screen program in it left out. */
export function terminalText(term: Terminal, from = 0): string {
  const buf = term.buffer.normal;
  const lines: { text: string; wrapped: boolean }[] = [];
  for (let y = from; y < buf.length; y++) {
    const line = buf.getLine(y);
    if (line) lines.push({ text: shownText(term, line).text, wrapped: line.isWrapped });
  }
  const text = joinLines(lines);
  return text && `${text}\n`;
}
