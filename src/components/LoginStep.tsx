import { useEffect, useState } from "react";
import { Bot, KeyRound, Loader2 } from "lucide-react";
import { useT } from "../i18n";
import { api } from "../lib/api";
import { Button, Field, Modal, PasswordInput } from "./ui";

/** What a server asks while a login to it goes on (a code), or that it waits (an approval on a phone). */
export interface LoginStep {
  /** The login it is a step of. */
  id: number;
  label: string;
  user: string;
  address: string;
  /** What the server says. */
  text: string;
  prompts: { text: string; echo: boolean }[];
  /** The last answer was not accepted. */
  again: boolean;
  /** The AI agent that logs in, when it isn't the person. */
  agent?: string;
  /** It is ssh-agent that waits, to sign with this key. */
  key?: { name: string; security: boolean };
}

/** A prompt's last line names the field; what stands above it (a menu of ways to confirm) is text. */
function split(prompt: string) {
  const lines = prompt.split("\n");
  const label = lines.pop() ?? "";
  return { above: lines.join("\n").trim(), label: label.replace(/[:：]\s*$/, "") };
}

export function LoginStepDialog({ step }: { step: LoginStep }) {
  const t = useT();
  const s = t.terminal.step;
  const [values, setValues] = useState<string[]>([]);
  const [sent, setSent] = useState(false);
  // Whether anything was typed in this login: then what it waits for is the answer's check.
  const [typed, setTyped] = useState(false);
  useEffect(() => {
    setValues(step.prompts.map(() => ""));
    setSent(false);
  }, [step]);

  const prompts = step.prompts.map((p) => ({ ...p, ...split(p.text) }));
  const asks = prompts.length > 0 && !sent;
  const said = [step.text, ...prompts.map((p) => p.above)].filter(Boolean).join("\n\n");
  const answer = () => {
    if (!asks || !values.some(Boolean)) return;
    setSent(true);
    setTyped(true);
    void api.loginAnswer(step.id, values);
  };

  return (
    <Modal
      title={step.label}
      width={400}
      onClose={() => void api.loginAnswer(step.id, null)}
      onSubmit={answer}
      footer={
        <>
          <Button type="button" variant="ghost" onClick={() => void api.loginAnswer(step.id, null)}>{t.common.cancel}</Button>
          {prompts.length > 0 && <Button type="submit" variant="primary" disabled={!asks || !values.some(Boolean)}>{t.common.connect}</Button>}
        </>
      }
    >
      <div className="hostkey-host mono">{step.user}@{step.address}</div>
      {step.agent && (
        <div className="login-agent">
          <Bot size={16} />
          <span>{s.agent(step.agent)}</span>
        </div>
      )}
      {said && <div className="modal-text login-said">{said}</div>}
      {asks ? (
        prompts.map((p, i) => {
          const set = (v: string) => setValues((all) => prompts.map((_, k) => (k === i ? v : (all[k] ?? ""))));
          const error = step.again && i === 0 ? s.again : null;
          return (
            <Field key={i} label={p.label} error={error}>
              {p.echo ? (
                <input className={`input mono ${error ? "invalid" : ""}`} value={values[i] ?? ""} onChange={(e) => set(e.target.value)} autoComplete="one-time-code" spellCheck={false} autoFocus={i === 0} />
              ) : (
                <PasswordInput value={values[i] ?? ""} onChange={set} invalid={!!error} autoFocus={i === 0} />
              )}
            </Field>
          );
        })
      ) : (
        <div className="login-wait">
          {step.key?.security ? <KeyRound size={16} className="login-touch" /> : <Loader2 size={16} className="spin" />}
          <span>{step.key ? (step.key.security ? s.touch : s.agentWaits) : typed ? s.checking : s.waiting}</span>
          {step.key && <span className="muted ellipsis">{step.key.name}</span>}
        </div>
      )}
    </Modal>
  );
}
