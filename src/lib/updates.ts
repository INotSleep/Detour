// Updates from the project's GitHub releases (Tauri's updater: signed, checked against the key built into the app).
// The Flatpak can't replace itself: it finds the new release's bundle, which the person downloads and opens.
import { tr } from "../i18n";
import { api, errorText } from "./api";
import { check, type Update } from "@tauri-apps/plugin-updater";
import { relaunch } from "@tauri-apps/plugin-process";

export interface UpdateInfo {
  version: string;
  notes?: string;
  /** Flatpak: the new bundle (or its release's page), to open in the browser instead of installing. */
  url?: string;
}

/** The update found by the last check, to install. */
let found: Update | null = null;

/** Nothing to compare with yet: not a failure. */
export const isNoReleases = (text: string) => text === tr().common.updates.noReleases;

/** Why a check failed, in words. */
export function updateErrorText(e: unknown): string {
  const text = String(e instanceof Error ? e.message : e);
  const t = tr().common.updates;
  if (/release JSON|404|not found/i.test(text)) return t.noReleases;
  if (/signature/i.test(text)) return t.badSignature;
  if (/network|dns|connect|timed? ?out|error sending request/i.test(text)) return t.offline;
  return text;
}

/** The newest release if it is newer than this app; null if this is the newest. */
export async function checkForUpdate(): Promise<UpdateInfo | null> {
  if (api.flatpak) {
    try {
      return await api.newerRelease();
    } catch (e) {
      throw new Error(errorText(e));
    }
  }
  found = await check();
  return found ? { version: found.version, notes: found.body } : null;
}

/** Downloads and installs the update found, reporting how much came in (0..1), then restarts the app. */
export async function installUpdate(onProgress: (share: number | null) => void): Promise<void> {
  if (!found) throw new Error("no update");
  let total = 0;
  let done = 0;
  await found.downloadAndInstall((e) => {
    if (e.event === "Started") total = e.data.contentLength ?? 0;
    if (e.event === "Progress") {
      done += e.data.chunkLength;
      onProgress(total ? done / total : null);
    }
  });
  await relaunch();
}
