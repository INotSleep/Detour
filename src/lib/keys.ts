// Mock key material. Real generation, parsing and encryption move to detour-core (ssh-key crate).

import { tr } from "../i18n";
import type { CertState, KeyCertificate, SshKey } from "./types";

const b64 = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const randomB64 = (n: number) => Array.from({ length: n }, () => b64[Math.floor(Math.random() * 64)]).join("");

export function fakePrivateKey(comment: string): string {
  const body = Array.from({ length: 6 }, () => randomB64(70)).join("\n");
  return `-----BEGIN OPENSSH PRIVATE KEY-----\n${body}\n-----END OPENSSH PRIVATE KEY-----\n# ${comment}\n`;
}

export function fakeKeyMaterial(algorithm: SshKey["algorithm"], comment: string) {
  return {
    fingerprint: `SHA256:${randomB64(7)}…${randomB64(4)}`,
    publicKey: `${algorithm === "ed25519" ? "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAI" : "ssh-rsa AAAAB3NzaC1yc2EAAAADAQABAAACAQ"}${randomB64(43)} ${comment}`,
    privateKey: fakePrivateKey(comment),
  };
}

export type ParsedKey = { ok: true; algorithm: "ed25519" | "rsa" } | { ok: false; error: string };

/** Recognises the private key formats ssh-keygen and PuTTYgen (OpenSSH export) produce. */
export function parsePrivateKey(text: string): ParsedKey {
  const t = text.trim();
  if (!t) return { ok: false, error: tr().common.errors.key.empty };
  if (/^(ssh-(ed25519|rsa)|ecdsa-sha2)/.test(t)) return { ok: false, error: tr().common.errors.key.public };
  if (/PuTTY-User-Key-File/.test(t)) return { ok: false, error: tr().common.errors.key.putty };
  const m = t.match(/-----BEGIN (OPENSSH|RSA|EC) PRIVATE KEY-----[\s\S]+-----END \1 PRIVATE KEY-----/);
  if (!m) return { ok: false, error: tr().common.errors.key.notKey };
  return { ok: true, algorithm: m[1] === "RSA" ? "rsa" : "ed25519" };
}

/** Name for an imported key: the file name or the comment after the key block. */
export function suggestKeyName(text: string, fileName?: string): string {
  if (fileName) return fileName.replace(/\.(pem|key)$/i, "");
  return text.match(/#\s*(\S+)\s*$/)?.[1] ?? "imported-key";
}

/** A certificate this close to its end shows as expiring soon (as `keys::EXPIRES_SOON` in the core). */
const EXPIRES_SOON = 7 * 24 * 60 * 60 * 1000;

/** A certificate's state now: the core's is as of when it sent the key. */
export function certState(c: Pick<KeyCertificate, "validAfter" | "validBefore">, now = Date.now()): CertState {
  if (now < c.validAfter) return "notYetValid";
  if (c.validBefore != null && now >= c.validBefore) return "expired";
  if (c.validBefore != null && c.validBefore - now <= EXPIRES_SOON) return "expiresSoon";
  return "valid";
}

/** Looks like an OpenSSH certificate line (`<type>-cert-v01@openssh.com <base64>`). */
export const isCertificateText = (text: string) => /^[a-z0-9-]+-cert-v01@openssh\.com\s+[A-Za-z0-9+/=]+/.test(text.trim());

/**
 * Reads an OpenSSH user certificate, for the demo and to show what a picked file holds; the core
 * checks it for real (and that it is the key's own). Null when it isn't one.
 */
export async function parseCertificate(text: string): Promise<KeyCertificate | null> {
  const line = text.trim();
  const m = line.match(/^([a-z0-9-]+-cert-v01@openssh\.com)\s+([A-Za-z0-9+/=]+)/);
  if (!m) return null;
  try {
    const bytes = Uint8Array.from(atob(m[2]), (c) => c.charCodeAt(0));
    let at = 0;
    const u32 = () => {
      if (at + 4 > bytes.length) throw new Error("short");
      const n = ((bytes[at] << 24) | (bytes[at + 1] << 16) | (bytes[at + 2] << 8) | bytes[at + 3]) >>> 0;
      at += 4;
      return n;
    };
    const u64 = () => u32() * 2 ** 32 + u32();
    const str = () => {
      const n = u32();
      if (at + n > bytes.length) throw new Error("short");
      at += n;
      return bytes.subarray(at - n, at);
    };
    const text8 = (b: Uint8Array) => new TextDecoder().decode(b);
    const type = text8(str());
    if (type !== m[1]) return null;
    str(); // nonce
    const fields = type.startsWith("ssh-dss") ? 4 : type.startsWith("ssh-rsa") ? 2 : type.startsWith("ecdsa") ? 2 : type.startsWith("sk-ecdsa") ? 3 : type.startsWith("sk-") ? 2 : 1;
    for (let i = 0; i < fields; i++) str();
    u64(); // serial
    if (u32() !== 1) return null; // a host's certificate
    const keyId = text8(str());
    const packed = str();
    const principals: string[] = [];
    for (let p = 0; p < packed.length; ) {
      const n = ((packed[p] << 24) | (packed[p + 1] << 16) | (packed[p + 2] << 8) | packed[p + 3]) >>> 0;
      principals.push(text8(packed.subarray(p + 4, p + 4 + n)));
      p += 4 + n;
    }
    const after = u64();
    const before = u64();
    str(); str(); str(); // critical options, extensions, reserved
    const ca = str();
    const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", ca));
    const caFingerprint = `SHA256:${btoa(String.fromCharCode(...digest)).replace(/=+$/, "")}`;
    const validAfter = after * 1000;
    // 2^64 - 1 is "forever"; past what a Date holds is the same.
    const validBefore = before >= 2 ** 53 ? null : before * 1000;
    return { line, keyId, principals, validAfter, validBefore, caFingerprint, state: certState({ validAfter, validBefore }) };
  } catch {
    return null;
  }
}
