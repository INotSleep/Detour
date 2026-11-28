import { useCallback, useEffect, useRef, useState } from "react";
import { Fingerprint, Lock } from "lucide-react";
import { useT } from "../i18n";
import { api, errorText, isCoreError, type VaultView } from "../lib/api";
import { Button, Field, PasswordInput } from "./ui";

const MIN_LENGTH = 8;

export function LockScreen({ mode, onUnlocked }: { mode: "setup" | "unlock"; onUnlocked: (view: VaultView | null) => void }) {
  const [password, setPassword] = useState("");
  const [repeat, setRepeat] = useState("");
  const [busy, setBusy] = useState<"password" | "hello" | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [shake, setShake] = useState(0);
  const hello = useQuickUnlock(mode === "unlock");
  const t = useT().app.lock;

  const setup = mode === "setup";
  const tooShort = setup && password.length < MIN_LENGTH;
  const mismatch = setup && password !== repeat;

  const submit = async () => {
    if (busy || !password) return;
    if (tooShort) return setError(t.minLength(MIN_LENGTH));
    if (mismatch) return setError(t.mismatch);
    setBusy("password");
    setError(null);
    try {
      onUnlocked(setup ? await api.vaultCreate(password) : await api.vaultUnlock(password));
    } catch (e) {
      setError(errorText(e));
      setShake((n) => n + 1);
      setPassword("");
      setBusy(null);
    }
  };

  const unlockHello = useCallback(async () => {
    setBusy("hello");
    setError(null);
    try {
      onUnlocked(await api.vaultUnlockQuick());
    } catch (e) {
      // Closing the prompt is the person's choice, not an error: the password field is right there.
      if (!(isCoreError(e) && e.kind === "cancelled")) setError(errorText(e));
      setBusy(null);
    }
  }, [onUnlocked]);

  // Windows Hello asks by itself once, when the window is in front: the fewest steps back in.
  const asked = useRef(false);
  useEffect(() => {
    if (!hello || asked.current) return;
    const ask = () => {
      if (asked.current) return;
      asked.current = true;
      void unlockHello();
    };
    if (document.hasFocus()) return ask();
    window.addEventListener("focus", ask, { once: true });
    return () => window.removeEventListener("focus", ask);
  }, [hello, unlockHello]);

  return (
    <div className="lock-screen">
      <form
        key={shake}
        className={`lock-card ${shake ? "shake" : ""}`}
        onSubmit={(e) => {
          e.preventDefault();
          void submit();
        }}
      >
        <div className="lock-icon">{setup ? <img src="/logo.svg" alt="" /> : <Lock size={22} />}</div>
        <h1>{setup ? t.setupTitle : t.lockedTitle}</h1>

        <Field label={setup ? t.newPassword : t.password}>
          <PasswordInput value={password} onChange={(v) => { setPassword(v); setError(null); }} invalid={!!error} autoFocus />
        </Field>
        {setup && (
          <Field label={t.repeat}>
            <PasswordInput value={repeat} onChange={(v) => { setRepeat(v); setError(null); }} />
          </Field>
        )}
        {error && <span className="field-error">{error}</span>}
        {setup && <span className="muted small">{t.noRecovery}</span>}

        <Button type="submit" variant="primary" className="block" loading={busy === "password"} disabled={!password || busy === "hello"}>
          {setup ? t.create : t.unlock}
        </Button>
        {hello && (
          <Button type="button" className="block" icon={Fingerprint} loading={busy === "hello"} disabled={busy === "password"} onClick={() => void unlockHello()}>
            {t.hello}
          </Button>
        )}
      </form>
    </div>
  );
}

/** Is Windows Hello on for this vault and usable here? */
function useQuickUnlock(unlocking: boolean): boolean {
  const [on, setOn] = useState(false);
  useEffect(() => {
    if (!unlocking) return;
    let alive = true;
    Promise.all([api.vaultStatus(), api.quickUnlockAvailable()])
      .then(([status, available]) => alive && setOn(status.quickUnlock && available))
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, [unlocking]);
  return on;
}
