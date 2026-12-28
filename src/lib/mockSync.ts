// Personal vault sync in a plain browser (no detour-core): enough to show every state.
import { driveNames, type CoreError, type Pairing, type SyncInfo, type SyncPlace } from "./api";

const off: SyncInfo = { enabled: false, location: null, git: false, pending: false, error: null, syncedAt: null, problems: [] };
let state: SyncInfo = { ...off };

const wait = (ms: number) => new Promise((r) => setTimeout(r, ms));
const chars = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const group = () => Array.from({ length: 4 }, () => chars[Math.floor(Math.random() * chars.length)]).join("");

/** Where a place is, as the status shows it. */
const where = (place: SyncPlace) => ("path" in place ? place.path : "drive" in place ? `${driveNames[place.drive.provider]}: ${place.drive.label}` : place.url);

function placed(place: SyncPlace): SyncInfo {
  const git = !("path" in place) && !("drive" in place);
  const storage = "path" in place ? "folder" : "drive" in place ? place.drive.provider : "git";
  return { ...off, enabled: true, git, storage, location: where(place), syncedAt: Date.now() };
}

export const demoSync = {
  async status() {
    return state;
  },
  async now() {
    await wait(600);
    if (state.enabled) state = { ...state, syncedAt: Date.now(), pending: false, error: null };
    return { changed: false, status: state };
  },
  async enable(place: SyncPlace) {
    await wait(700);
    // A place named so stands for one another device already syncs through.
    if (where(place).includes("existing")) throw { kind: "syncExists" } satisfies CoreError;
    state = placed(place);
    return state;
  },
  async join(place: SyncPlace, code: string, merge: boolean) {
    await wait(900);
    if (!/^[0-9A-Z]{4}(-?[0-9A-Z]{4}){3}$/i.test(code.trim()) && !/^DETOUR-RECOVERY/i.test(code.trim())) throw { kind: "invalidCode" } satisfies CoreError;
    // The demo has hosts of its own: they go to the vault only once the person agrees.
    if (!merge) throw { kind: "syncHasRecords" } satisfies CoreError;
    state = placed(place);
    return state;
  },
  async addDevice(): Promise<Pairing> {
    await wait(800);
    return { code: [group(), group(), group(), group()].join("-"), expiresAt: Date.now() + 60 * 60 * 1000 };
  },
  async recoveryKey() {
    return `DETOUR-RECOVERY-${group()[0]}${Array.from({ length: 27 }, group).join("-")}`;
  },
  async disable() {
    state = { ...off };
  },
};
