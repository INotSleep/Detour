import { useEffect, useState } from "react";
import { KeyRound, Loader2, ShieldCheck } from "lucide-react";
import { useT } from "../i18n";
import { api, errorText, type SystemKey } from "../lib/api";
import type { AgentKey, Host } from "../lib/types";
import { Button, Field, Modal } from "./ui";

/** The keys ssh-agent has now; null until it answers. */
function useSystemKeys() {
  const [keys, setKeys] = useState<SystemKey[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    let gone = false;
    void api.sshAgentKeys().then((k) => gone || setKeys(k), (e) => gone || setError(errorText(e)));
    return () => void (gone = true);
  }, []);
  return { keys, error };
}

/**
 * Which of ssh-agent's keys a login tries first, and which after it: a field for each chosen so
 * far and one more, which is any of the rest until a key is chosen there too.
 */
export function AgentKeysFields({ value, onChange }: { value: AgentKey[]; onChange: (keys: AgentKey[]) => void }) {
  const t = useT().hosts.form;
  const { keys, error } = useSystemKeys();
  const now = keys ?? [];
  const free = (i: number) => now.filter((k) => !value.some((v, n) => n !== i && v.fingerprint === k.fingerprint));
  const set = (i: number, fingerprint: string) => {
    const k = now.find((x) => x.fingerprint === fingerprint);
    // Any key: nothing after it is left to choose.
    onChange(k ? [...value.slice(0, i), { fingerprint, name: k.name }, ...value.slice(i + 1)] : value.slice(0, i));
  };
  const rows = value.length < Math.max(now.length - 1, 1) ? value.length + 1 : value.length;
  return (
    <>
      {Array.from({ length: rows }, (_, i) => {
        const chosen = value[i];
        // On a security key that isn't plugged in, or in another agent: it stays chosen.
        const away = chosen && keys && !now.some((k) => k.fingerprint === chosen.fingerprint);
        return (
          <Field key={i} label={i === 0 ? t.agentKey : t.agentKeyThen} error={i === 0 ? error : null}>
            <select className="input" value={chosen?.fingerprint ?? ""} disabled={!keys && !chosen} onChange={(e) => set(i, e.target.value)}>
              <option value="">{t.agentAny}</option>
              {chosen && (away || !keys) && <option value={chosen.fingerprint}>{away ? t.agentAway(chosen.name) : chosen.name}</option>}
              {free(i).map((k) => <option key={k.fingerprint} value={k.fingerprint}>{k.name}</option>)}
            </select>
          </Field>
        );
      })}
    </>
  );
}

/** Picks a key of ssh-agent to connect to a host with, this once. */
export function ConnectWithDialog({ host, onPick, onClose }: { host: Host; onPick: (key: SystemKey) => void; onClose: () => void }) {
  const t = useT();
  const { keys, error } = useSystemKeys();
  return (
    <Modal title={t.hosts.connectWith.title(host.label)} width={420} onClose={onClose} footer={<Button type="button" variant="ghost" onClick={onClose}>{t.common.cancel}</Button>}>
      {error ? (
        <span className="err-text">{error}</span>
      ) : !keys ? (
        <div className="login-wait"><Loader2 size={16} className="spin" /></div>
      ) : keys.length === 0 ? (
        <span className="muted">{t.hosts.connectWith.none}</span>
      ) : (
        <div className="agent-keys">
          {keys.map((k, i) => (
            <button
              key={k.fingerprint}
              type="button"
              className="palette-item"
              autoFocus={i === 0}
              onClick={() => {
                onClose();
                onPick(k);
              }}
            >
              <span className="palette-go-icon">{k.security ? <ShieldCheck size={14} /> : <KeyRound size={14} />}</span>
              <span className="agent-key-name">{k.name}</span>
              <span className="grow" />
              <span className="muted small mono">{k.algorithm.replace(/@.*/, "")}</span>
            </button>
          ))}
        </div>
      )}
    </Modal>
  );
}
