import { useEffect, useState } from "react";
import { Bot, Check, ChevronDown, ChevronUp, Loader2, Plus, Search, TriangleAlert } from "lucide-react";
import { api, errorText, type AgentReach, type AgentRequest, type AgentSnippet, type AgentSnippetReach, type AgentRun, type McpClient, type AgentScope, type AgentToken, type AgentTtl } from "../lib/api";
import { copyText, formatAgo, useStore } from "../lib/store";
import { listGroups } from "../lib/groups";
import type { Workspace } from "../lib/types";
import { Button, Checkbox, Field, Modal, Segmented, useSettled } from "./ui";
import { locale, useT } from "../i18n";

const TTLS: AgentTtl[] = ["2h", "1d", "7d", "never"];
/** Characters that move or reorder text: C0, DEL, C1 and the direction marks. */
const hidden = (code: number) => code < 0x20 || (code >= 0x7f && code <= 0x9f) || code === 0x61c || code === 0x200e || code === 0x200f || (code >= 0x202a && code <= 0x202e) || (code >= 0x2066 && code <= 0x2069);

/** What an agent sent (or a team named), with control and direction characters shown as marks: they
 *  could otherwise hide part of it or show it in another order. Line breaks stay in commands. */
export function marked(text: string, lines = false): string {
  let out = "";
  for (const c of text) {
    const code = c.codePointAt(0) ?? 0;
    if (!hidden(code) || (lines && (c === "\n" || c === "\t"))) out += c;
    else out += "\\" + (code < 0x80 ? "x" + code.toString(16).padStart(2, "0") : "u" + code.toString(16).padStart(4, "0"));
  }
  return out;
}
const hostName = (h: { label: string; team: string | null }) => marked(h.team ? `${h.team} / ${h.label}` : h.label);

/** What an agent waits on: access for a token, or a command of a token that asks each time. */
export function AgentRequestDialog({ request, onDone }: { request: AgentRequest; onDone: () => void }) {
  return request.type === "access" ? <AccessDialog request={request} onDone={onDone} /> : <CommandDialog request={request} onDone={onDone} />;
}

function AccessDialog({ request, onDone }: { request: Extract<AgentRequest, { type: "access" }>; onDone: () => void }) {
  const t = useT().agents;
  const { toast } = useStore();
  const [picks, setPicks] = useState<Picks>(() => new Set(request.hosts.map((h) => `h|${h.vaultId}|${h.hostId}`)));
  const [snippetPicks, setSnippetPicks] = useState<Picks>(() => new Set(request.everySnippet ? ["all"] : request.snippets.map((x) => `s|${x.vaultId}|${x.id}`)));
  const [scopes, setScopes] = useState(() => new Set(request.scopes));
  const [ttl, setTtl] = useState<AgentTtl>(request.ttl);
  const [busy, setBusy] = useState(false);

  const answer = async (allow: boolean) => {
    if (busy) return;
    setBusy(true);
    try {
      const { reach, hosts } = accessOf(picks);
      const got = await api.agentsAnswer(request.id, allow, allow ? { ttl, scopes: [...scopes], hosts, reach, snippets: snippetsOf(snippetPicks) } : {});
      if (allow && got) {
        toast({
          text: t.access.granted(marked(request.agent)),
          tone: "success",
          action: { label: t.access.copyToken, run: () => void copyText(got.token).then((ok) => ok && toast({ text: t.access.tokenCopied, tone: "success" })) },
        });
      }
    } catch (e) {
      toast({ text: errorText(e), tone: "error" });
    }
    onDone();
  };

  const settled = useSettled();
  const canAllow = (picks.size > 0 || snippetPicks.size > 0) && scopes.size > 0 && settled;
  const withSnippets = request.everySnippet || request.snippets.length > 0 || [...scopes].some(isSnippetScope);
  return (
    <Modal
      title={t.access.title(marked(request.agent))}
      width={520}
      guarded
      scroll
      onClose={() => void answer(false)}
      onSubmit={() => canAllow && void answer(true)}
      footer={
        <>
          <Button type="button" variant="ghost" onClick={() => void answer(false)}>{t.access.deny}</Button>
          <Button type="submit" variant="primary" icon={Check} loading={busy} disabled={!canAllow}>{t.access.allow}</Button>
        </>
      }
    >
      {request.reason && <div className="agent-reason">{marked(request.reason)}</div>}
      {request.hosts.length > 0 && (
        <div className="agent-group">
          <span className="agent-label">{t.access.hosts}</span>
          <HostPicker picks={picks} setPicks={setPicks} only={request.hosts} />
        </div>
      )}
      <div className="agent-group">
        <span className="agent-label">{t.access.rights}</span>
        <ScopeLevels scopes={scopes} setScopes={setScopes} asked={request.scopes} />
      </div>
      {withSnippets && (
        <div className="agent-group">
          <span className="agent-label">{t.access.snippets}</span>
          <SnippetPicker picks={snippetPicks} setPicks={setSnippetPicks} only={request.everySnippet ? undefined : request.snippets} />
        </div>
      )}
      <div className="agent-group">
        <span className="agent-label">{t.access.ttl}</span>
        <Segmented className="segmented-fill" value={ttl} onChange={setTtl} options={TTLS.map((v) => ({ value: v, label: t.ttl[v] }))} />
      </div>
    </Modal>
  );
}

/* ---------- what an access covers: an agent's request and Settings → AI agents edit it alike ---------- */

/** Picks by key: "all", "v|<vault>", "g|<vault>|<name>", "m|<vault>|<id>", "h|<vault>|<host>". */
type Picks = Set<string>;

function accessOf(picks: Picks): { reach: AgentReach[]; hosts: { vaultId: string; hostId: string }[] } {
  const reach: AgentReach[] = [];
  const hosts: { vaultId: string; hostId: string }[] = [];
  for (const k of picks) {
    const [kind, v = "", ...rest] = k.split("|");
    const x = rest.join("|");
    if (kind === "all") reach.push({ type: "all" });
    else if (kind === "v") reach.push({ type: "vault", vaultId: v });
    else if (kind === "g") reach.push({ type: "group", vaultId: v, name: x });
    else if (kind === "m") reach.push({ type: "myGroup", vaultId: v, id: x });
    else if (kind === "h") hosts.push({ vaultId: v, hostId: x });
  }
  return { reach, hosts };
}

/** Rights as levels, each holding the one before it: what the checkboxes of scopes meant one by one. */
const LEVELS: { key: "terminal" | "files" | "tunnels" | "vault" | "snippets" | "hostkeys"; steps: ("terminalAsk" | "terminalFree" | "filesRead" | "filesWrite" | "tunnelsStart" | "vaultEdit" | "snippetsRun" | "snippetsEdit" | "hostkeysAccept")[]; scopes: AgentScope[][] }[] = [
  { key: "terminal", steps: ["terminalAsk", "terminalFree"], scopes: [["connect"], ["connect", "exec"]] },
  { key: "files", steps: ["filesRead", "filesWrite"], scopes: [["files:read"], ["files:read", "files:write"]] },
  { key: "tunnels", steps: ["tunnelsStart"], scopes: [["tunnels"]] },
  { key: "vault", steps: ["vaultEdit"], scopes: [["vault:edit"]] },
  { key: "snippets", steps: ["snippetsRun", "snippetsEdit"], scopes: [["snippets:run"], ["snippets:run", "snippets:edit"]] },
  { key: "hostkeys", steps: ["hostkeysAccept"], scopes: [["hostkeys:new"]] },
];
const isSnippetScope = (s: AgentScope) => s === "snippets:run" || s === "snippets:edit";

/** Snippet picks by key: "all", "v|<vault>", "s|<vault>|<id>". */
function snippetsOf(picks: Picks): AgentSnippetReach[] {
  return [...picks].map((k) => {
    const [kind, v = "", ...rest] = k.split("|");
    return kind === "all" ? { type: "all" as const } : kind === "v" ? { type: "vault" as const, vaultId: v } : { type: "one" as const, vaultId: v, id: rest.join("|") };
  });
}

/**
 * The snippets an access names, vault by vault, as hosts are picked: in Settings every snippet, a
 * vault's (its later ones too) or one by one; in an agent's request (`only`) those it asked for.
 */
function SnippetPicker({ picks, setPicks, only }: { picks: Picks; setPicks: (f: (p: Picks) => Picks) => void; only?: AgentSnippet[] }) {
  const t = useT().agents.rule;
  const { ws } = useStore();
  const [open, setOpen] = useState<Set<string>>(() => new Set());
  const all = picks.has("all");
  const vaults = [...ws.vaults].sort((a, b) => (a.kind === "personal" ? -1 : b.kind === "personal" ? 1 : 0));
  const rows = vaults
    .map((v) => ({ v, offered: only ? only.filter((x) => x.vaultId === v.id) : ws.snippets.filter((x) => x.vaultId === v.id).map((x) => ({ vaultId: v.id, id: x.id, name: x.name, team: null })), size: ws.snippets.filter((x) => x.vaultId === v.id).length }))
    .filter((r) => r.offered.length > 0);
  const edit = (f: (next: Picks) => void) =>
    setPicks((p) => {
      const next = new Set(p);
      f(next);
      return next;
    });
  return (
    <div className="agent-tree">
      {!only && (
        <div className="agent-vault-row">
          <Checkbox checked={all} onChange={(on) => edit((n) => (on ? n.add("all") : n.delete("all")))}>{t.allSnippets}</Checkbox>
        </div>
      )}
      {!all &&
        rows.map(({ v, offered, size }) => {
          const whole = picks.has(`v|${v.id}`);
          const count = whole ? offered.length : offered.filter((x) => picks.has(`s|${v.id}|${x.id}`)).length;
          const full = whole || count === offered.length;
          const expanded = open.has(v.id);
          return (
            <div key={v.id} className="agent-vault">
              <div className="agent-vault-row" onClick={() => setOpen((s) => {
                const next = new Set(s);
                if (!next.delete(v.id)) next.add(v.id);
                return next;
              })}>
                <span onClick={(e) => e.stopPropagation()}>
                  <Checkbox
                    checked={full}
                    mixed={count > 0}
                    onChange={(on) =>
                      edit((n) => {
                        for (const k of [...n]) if (k.startsWith(`s|${v.id}|`)) n.delete(k);
                        n.delete(`v|${v.id}`);
                        if (on && only) for (const x of offered) n.add(`s|${v.id}|${x.id}`);
                        else if (on) n.add(`v|${v.id}`);
                      })
                    }
                  >
                    {marked(v.name)}
                  </Checkbox>
                </span>
                <span className="agent-count">{whole ? t.allCount(size) : t.count(count, offered.length)}</span>
                {expanded ? <ChevronUp size={15} className="agent-chevron" /> : <ChevronDown size={15} className="agent-chevron" />}
              </div>
              {expanded && (
                <div className="agent-vault-items">
                  <div className="agent-grid">
                    {offered.map((x) => (
                      <Checkbox key={x.id} checked={whole || picks.has(`s|${v.id}|${x.id}`)} onChange={(on) => edit((n) => {
                        // A vault picked whole becomes its snippets one by one, so one can be left out.
                        if (n.delete(`v|${v.id}`)) for (const o of offered) n.add(`s|${v.id}|${o.id}`);
                        if (on) n.add(`s|${v.id}|${x.id}`);
                        else n.delete(`s|${v.id}|${x.id}`);
                      })}>
                        {marked(x.name)}
                      </Checkbox>
                    ))}
                  </div>
                </div>
              )}
            </div>
          );
        })}
    </div>
  );
}
/** A row's level in a set of scopes: the highest whose own scope is there ("exec" alone is "without asking"). */
const levelOf = (row: (typeof LEVELS)[number], scopes: Iterable<AgentScope>) => {
  const have = new Set(scopes);
  for (let i = row.scopes.length - 1; i >= 0; i--) if (have.has(row.scopes[i][row.scopes[i].length - 1])) return String(i + 1);
  return "0";
};
/** The rows no level of `LEVELS` stands for are kept as they are. */
function ScopeLevels({ scopes, setScopes, asked }: { scopes: Set<AgentScope>; setScopes: (s: Set<AgentScope>) => void; asked?: AgentScope[] }) {
  const t = useT().agents.levels;
  return (
    <div className="agent-levels">
      {LEVELS.map((row) => (
        <div key={row.key} className="agent-level">
          <span className="agent-level-name">{t[row.key]}</span>
          <Segmented
            className="segmented-fill"
            value={levelOf(row, scopes)}
            marked={asked ? levelOf(row, asked) : undefined}
            markedTip={t.asked}
            onChange={(v) => {
              const next = new Set([...scopes].filter((s) => !row.scopes.flat().includes(s)));
              if (v !== "0") for (const s of row.scopes[Number(v) - 1]) next.add(s);
              setScopes(next);
            }}
            options={[{ value: "0", label: t.no }, ...row.steps.map((step, i) => ({ value: String(i + 1), label: t[step] }))]}
          />
        </div>
      ))}
    </div>
  );
}

/**
 * The hosts an access reaches, vault by vault. Settings (no `only`): a vault picked whole (its hosts
 * to come too), its groups, hosts one by one, or every host. An agent's request (`only`: the hosts
 * it asked for, the core gives no others by name): those hosts, a vault's checkbox picking all of
 * its asked ones, nothing wider.
 */
function HostPicker({ picks, setPicks, only }: { picks: Picks; setPicks: (f: (p: Picks) => Picks) => void; only?: { vaultId: string; hostId: string; label: string }[] }) {
  const tt = useT();
  const t = tt.agents.rule;
  const { ws } = useStore();
  const [open, setOpen] = useState<Set<string>>(() => new Set());
  const [query, setQuery] = useState("");
  const q = query.trim().toLowerCase();
  const all = picks.has("all");

  const vaults = [...ws.vaults]
    .sort((a, b) => (a.kind === "personal" ? -1 : b.kind === "personal" ? 1 : 0))
    .filter((v) => !only || only.some((h) => h.vaultId === v.id));
  const rows = vaults.map((v) => {
    const vHosts = ws.hosts.filter((h) => h.vaultId === v.id);
    const offered = only ? only.filter((h) => h.vaultId === v.id).map((h) => ({ id: h.hostId, label: h.label, group: vHosts.find((x) => x.id === h.hostId)?.group ?? "" })) : vHosts.map((h) => ({ id: h.id, label: h.label, group: h.group }));
    const shared = listGroups(vHosts, ws.groups.filter((g) => g.vaultId === v.id), false).filter((g) => g.name);
    const mine = v.kind === "team" ? ws.layouts[v.id]?.groups ?? [] : [];
    return { v, offered, shared: only ? [] : shared, mine: only ? [] : mine, size: vHosts.length };
  });
  const total = rows.reduce((n, r) => n + r.offered.length, 0);

  const edit = (f: (next: Picks) => void) =>
    setPicks((p) => {
      const next = new Set(p);
      f(next);
      return next;
    });
  /** A vault picked whole becomes its hosts one by one, so one of them can be left out. */
  const unwhole = (next: Picks, r: (typeof rows)[number]) => {
    if (!next.delete(`v|${r.v.id}`)) return;
    for (const h of r.offered) next.add(`h|${r.v.id}|${h.id}`);
  };

  return (
    <div className="agent-hosts">
      {total > 6 && (
        <div className="agent-search">
          <Search size={14} />
          <input className="input" value={query} onChange={(e) => setQuery(e.target.value)} placeholder={t.search} />
        </div>
      )}
      <div className="agent-tree">
        {!only && (
          <div className="agent-vault-row">
            <Checkbox checked={all} onChange={(on) => edit((n) => (on ? n.add("all") : n.delete("all")))}>{t.all}</Checkbox>
          </div>
        )}
        {!all &&
          rows.map((r) => {
            const { v } = r;
            const vMatch = !q || marked(v.name).toLowerCase().includes(q);
            const hosts = r.offered.filter((h) => vMatch || h.label.toLowerCase().includes(q));
            const shared = r.shared.filter((g) => vMatch || g.name.toLowerCase().includes(q));
            const mine = r.mine.filter((g) => vMatch || g.name.toLowerCase().includes(q));
            if (!r.offered.length || (!hosts.length && !shared.length && !mine.length)) return null;
            const whole = picks.has(`v|${v.id}`);
            const pickedGroups = new Set(r.shared.filter((g) => picks.has(`g|${v.id}|${g.name}`)).map((g) => g.name));
            const pickedMine = r.mine.filter((g) => picks.has(`m|${v.id}|${g.id}`));
            const covered = (h: { id: string; group: string }) => whole || picks.has(`h|${v.id}|${h.id}`) || pickedGroups.has(h.group) || pickedMine.some((g) => g.hosts.includes(h.id));
            const count = r.offered.filter(covered).length;
            const some = count > 0 || pickedGroups.size > 0 || pickedMine.length > 0;
            const full = whole || count === r.offered.length;
            const expanded = open.has(v.id) || !!q;
            return (
              <div key={v.id} className="agent-vault">
                <div
                  className="agent-vault-row"
                  onClick={() => setOpen((s) => {
                    const next = new Set(s);
                    if (!next.delete(v.id)) next.add(v.id);
                    return next;
                  })}
                >
                  <span onClick={(e) => e.stopPropagation()}>
                    <Checkbox
                      checked={full}
                      mixed={some}
                      onChange={(on) =>
                        edit((n) => {
                          for (const k of [...n]) if (k.startsWith(`h|${v.id}|`) || k.startsWith(`g|${v.id}|`) || k.startsWith(`m|${v.id}|`)) n.delete(k);
                          n.delete(`v|${v.id}`);
                          if (on && only) for (const h of r.offered) n.add(`h|${v.id}|${h.id}`);
                          else if (on) n.add(`v|${v.id}`);
                        })
                      }
                    >
                      {marked(v.name)}
                    </Checkbox>
                  </span>
                  <span className="agent-count">{whole ? t.allCount(r.size) : t.count(count, r.offered.length)}</span>
                  {expanded ? <ChevronUp size={15} className="agent-chevron" /> : <ChevronDown size={15} className="agent-chevron" />}
                </div>
                {expanded && (
                  <div className="agent-vault-items">
                    {(shared.length > 0 || mine.length > 0) && (
                      <>
                        <span className="agent-sub">{t.groups}</span>
                        <div className="agent-grid">
                          {shared.map((g) => (
                            <Checkbox key={g.key} checked={whole || pickedGroups.has(g.name)} onChange={(on) => edit((n) => {
                              unwhole(n, r);
                              if (on) n.add(`g|${v.id}|${g.name}`);
                              else {
                                n.delete(`g|${v.id}|${g.name}`);
                                for (const h of r.offered) if (h.group === g.name) n.delete(`h|${v.id}|${h.id}`);
                              }
                            })}>
                              {marked(g.name)}
                            </Checkbox>
                          ))}
                          {mine.map((g) => (
                            <Checkbox key={g.id} checked={whole || picks.has(`m|${v.id}|${g.id}`)} onChange={(on) => edit((n) => {
                              unwhole(n, r);
                              if (on) n.add(`m|${v.id}|${g.id}`);
                              else {
                                n.delete(`m|${v.id}|${g.id}`);
                                for (const id of g.hosts) n.delete(`h|${v.id}|${id}`);
                              }
                            })}>
                              {marked(g.name)} <span className="muted">({t.mine})</span>
                            </Checkbox>
                          ))}
                        </div>
                      </>
                    )}
                    {hosts.length > 0 && (
                      <>
                        <span className="agent-sub">{t.single}</span>
                        <div className="agent-grid">
                          {hosts.map((h) => (
                            <Checkbox key={h.id} checked={covered(h)} onChange={(on) => edit((n) => {
                              unwhole(n, r);
                              if (on) n.add(`h|${v.id}|${h.id}`);
                              else {
                                n.delete(`h|${v.id}|${h.id}`);
                                // Left out of a group picked as a whole: the group's other hosts stay, one by one.
                                for (const g of [...r.shared.filter((x) => n.has(`g|${v.id}|${x.name}`) && x.name === h.group)]) {
                                  n.delete(`g|${v.id}|${g.name}`);
                                  for (const o of r.offered) if (o.group === g.name && o.id !== h.id) n.add(`h|${v.id}|${o.id}`);
                                }
                                for (const g of r.mine.filter((x) => n.has(`m|${v.id}|${x.id}`) && x.hosts.includes(h.id))) {
                                  n.delete(`m|${v.id}|${g.id}`);
                                  for (const id of g.hosts) if (id !== h.id && r.offered.some((o) => o.id === id)) n.add(`h|${v.id}|${id}`);
                                }
                              }
                            })}>
                              {marked(h.label)}
                            </Checkbox>
                          ))}
                        </div>
                      </>
                    )}
                  </div>
                )}
              </div>
            );
          })}
      </div>
    </div>
  );
}

function CommandDialog({ request, onDone }: { request: Extract<AgentRequest, { type: "command" }>; onDone: () => void }) {
  const t = useT().agents;
  const { toast } = useStore();
  const [always, setAlways] = useState(false);
  const settled = useSettled();
  const answer = async (allow: boolean) => {
    if (allow && !settled) return;
    try {
      await api.agentsAnswer(request.id, allow, { always: allow && always });
    } catch (e) {
      toast({ text: errorText(e), tone: "error" });
    }
    onDone();
  };
  return (
    <Modal
      title={t.command.title(marked(request.agent))}
      width={520}
      guarded
      onClose={() => void answer(false)}
      onSubmit={() => void answer(true)}
      footer={
        <>
          <Button type="button" variant="ghost" onClick={() => void answer(false)}>{t.command.deny}</Button>
          <Button type="submit" variant="primary" disabled={!settled}>{t.command.allow}</Button>
        </>
      }
    >
      <span className="agent-label">{t.command.on(hostName(request.host))}</span>
      <pre className="export-preview mono agent-command">{marked(request.command, true)}</pre>
      <Checkbox checked={always} onChange={setAlways}>{t.command.always}</Checkbox>
    </Modal>
  );
}

/** What a token reaches, briefly: "All hosts", "Acme", "Acme: Prod", host names. */
function reachParts(ws: Workspace, tk: AgentToken, t: ReturnType<typeof useT>["agents"]): string[] {
  const vaultName = (id: string) => ws.vaults.find((v) => v.id === id)?.name ?? id;
  const parts = tk.reach.map((r) => {
    if (r.type === "all") return t.rule.all;
    if (r.type === "vault") return vaultName(r.vaultId);
    if (r.type === "group") return `${vaultName(r.vaultId)}: ${r.name}`;
    const g = ws.layouts[r.vaultId]?.groups.find((x) => x.id === r.id);
    return `${vaultName(r.vaultId)}: ${g?.name ?? "?"} (${t.rule.mine})`;
  });
  const snippets = tk.snippets.flatMap((r) => (r.type === "all" ? [t.rule.allSnippets] : r.type === "vault" ? [t.settings.snippetsOf(vaultName(r.vaultId))] : []));
  return [...parts, ...tk.named.map(hostName), ...snippets, ...tk.snippetNames.map((x) => marked(x.team ? `${x.team} / ${x.name}` : x.name))];
}

/** Settings → AI agents: who has access to what, changing it, giving it ahead and revoking it. */
export function AgentsSettings() {
  const t = useT().agents;
  const { ws, toast } = useStore();
  const [tokens, setTokens] = useState<AgentToken[] | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [editing, setEditing] = useState<AgentToken | "new" | null>(null);

  const load = () => void api.agentsList().then(setTokens).catch(() => setTokens([]));
  useEffect(() => {
    load();
    return api.onCoreEvent((e) => {
      if (e.name === "agents.changed" || e.name === "unlocked") load();
    });
  }, []);

  const revoke = async (tk: AgentToken) => {
    setBusy(tk.id);
    try {
      await api.agentsRevoke(tk.id);
      setTokens((list) => list?.filter((x) => x.id !== tk.id) ?? null);
      toast({ text: t.settings.revoked(marked(tk.agent)), tone: "success" });
    } catch (e) {
      toast({ text: errorText(e), tone: "error" });
    }
    setBusy(null);
  };

  if (!tokens) return null;
  return (
    <section className="settings-group">
      <div className="section-head">
        <h3 className="section-title">{t.settings.title}</h3>
        <Button size="sm" icon={Plus} onClick={() => setEditing("new")}>{t.settings.add}</Button>
      </div>
      {tokens.length === 0 && <div className="setting muted small">{t.settings.none}</div>}
      {tokens.map((tk) => {
        const when = tk.expired ? t.settings.expired : tk.expiresAt ? t.settings.expires(new Date(tk.expiresAt).toLocaleString(locale(), { day: "numeric", month: "short", hour: "2-digit", minute: "2-digit" })) : t.settings.untilRevoked;
        const parts = reachParts(ws, tk, t);
        const shown = parts.length > 3 ? [...parts.slice(0, 2), t.settings.more(parts.length - 2)] : parts;
        return (
          <div key={tk.id} className="setting agent-token">
            <Bot size={18} className="agent-icon" />
            <div className="agent-token-main">
              <span className="agent-token-name">{marked(tk.agent)}</span>
              <span className="muted small" title={parts.join(", ")}>
                {shown.join(", ")} · {tk.scopes.map((s: AgentScope) => t.scopesShort[s]).join(", ")}
              </span>
              <span className={`small ${tk.expired ? "err-text" : "muted"}`}>
                {when}
                {tk.lastUsed ? ` · ${t.settings.used(formatAgo(tk.lastUsed))}` : ""}
              </span>
            </div>
            <Button size="sm" variant="ghost" onClick={() => setEditing(tk)}>{t.settings.edit}</Button>
            <Button size="sm" loading={busy === tk.id} onClick={() => void revoke(tk)}>{t.settings.revoke}</Button>
          </div>
        );
      })}
      {editing && (
        <RuleDialog
          token={editing === "new" ? null : editing}
          onClose={() => setEditing(null)}
          onSaved={() => {
            setEditing(null);
            load();
          }}
        />
      )}
    </section>
  );
}

const OTHER = "other:";

/** Access made or changed by the person: an agent, the hosts it reaches, what it may do, for how long. */
function RuleDialog({ token, onClose, onSaved }: { token: AgentToken | null; onClose: () => void; onSaved: () => void }) {
  const tt = useT();
  const t = tt.agents;
  const { toast } = useStore();
  const [clients, setClients] = useState<McpClient[] | null>(null);
  useEffect(() => void api.mcpClients().then((c) => setClients(c.filter((x) => x.installed))).catch(() => setClients([])), []);
  const [client, setClient] = useState<string | null>(null);
  const picked = client ?? clients?.[0]?.id ?? OTHER;
  const [name, setName] = useState("");

  const [picks, setPicks] = useState<Picks>(() => {
    const out = new Set<string>();
    for (const r of token?.reach ?? []) {
      out.add(r.type === "all" ? "all" : r.type === "vault" ? `v|${r.vaultId}` : r.type === "group" ? `g|${r.vaultId}|${r.name}` : `m|${r.vaultId}|${r.id}`);
    }
    for (const h of token?.named ?? []) out.add(`h|${h.vaultId}|${h.hostId}`);
    return out;
  });
  const [snippetPicks, setSnippetPicks] = useState<Picks>(() => new Set([...(token?.snippets ?? []).map((r) => (r.type === "all" ? "all" : r.type === "vault" ? `v|${r.vaultId}` : `s|${r.vaultId}|${r.id}`))]));
  const [scopes, setScopes] = useState<Set<AgentScope>>(() => new Set(token?.scopes ?? ["exec", "hostkeys:new"]));
  const [ttl, setTtl] = useState<AgentTtl | null>(token ? null : "never");
  const [touched, setTouched] = useState(false);
  const [busy, setBusy] = useState(false);
  const { reach, hosts } = accessOf(picks);
  const agent = token?.agent ?? (picked === OTHER ? name.trim() : clients?.find((c) => c.id === picked)?.name ?? "");
  const withSnippets = [...scopes].some(isSnippetScope);
  const snippets = withSnippets ? snippetsOf(snippetPicks) : [];
  const error = !agent
    ? t.rule.nameRequired
    : !reach.length && !hosts.length && !snippets.length
      ? t.rule.pickHosts
      : !scopes.size
        ? t.rule.pickRights
        : withSnippets && !snippets.length
          ? t.rule.pickSnippets
          : null;

  const save = async () => {
    setTouched(true);
    if (error || busy) return;
    setBusy(true);
    try {
      const got = await api.agentsSet({ id: token?.id, agent, reach, hosts, scopes: [...scopes], snippets, ttl: ttl ?? undefined });
      if (token) toast({ text: t.rule.saved, tone: "success" });
      else if (picked !== OTHER && got.token) {
        // Not in the client's config, the access would only wait there unused.
        await api.mcpClientToken(picked, got.token).catch(async (e) => {
          await api.agentsRevoke(got.tokenId).catch(() => {});
          throw e;
        });
        toast({ text: t.rule.given(agent), tone: "success" });
      } else if (got.token) {
        const secret = got.token;
        toast({ text: t.rule.givenCopy(agent), tone: "success", action: { label: t.access.copyToken, run: () => void copyText(secret).then((ok) => ok && toast({ text: t.access.tokenCopied, tone: "success" })) } });
      }
      onSaved();
    } catch (e) {
      toast({ text: errorText(e), tone: "error" });
    }
    setBusy(false);
  };

  if (!clients) return null;
  return (
    <Modal
      title={token ? t.rule.title(marked(token.agent)) : t.rule.titleNew}
      width={520}
      scroll
      onClose={onClose}
      onSubmit={() => void save()}
      footer={
        <>
          {touched && error && <span className="err-text small modal-foot-left">{error}</span>}
          <Button type="button" variant="ghost" onClick={onClose}>{tt.common.cancel}</Button>
          <Button type="submit" variant="primary" loading={busy}>{token ? t.rule.save : t.rule.give}</Button>
        </>
      }
    >
      {!token && (
        <div className="agent-group">
          <span className="agent-label">{t.rule.agent}</span>
          <Segmented className="segmented-fill" value={picked} onChange={setClient} options={[...clients.map((c) => ({ value: c.id, label: c.name })), { value: OTHER, label: t.rule.other }]} />
          {picked === OTHER && (
            <Field label={t.rule.name}>
              <input className="input" value={name} onChange={(e) => setName(e.target.value)} placeholder="Codex" autoFocus />
            </Field>
          )}
        </div>
      )}
      <div className="agent-group">
        <span className="agent-label">{t.rule.hosts}</span>
        <HostPicker picks={picks} setPicks={setPicks} />
      </div>
      <div className="agent-group">
        <span className="agent-label">{t.access.rights}</span>
        <ScopeLevels scopes={scopes} setScopes={setScopes} />
      </div>
      {withSnippets && (
        <div className="agent-group">
          <span className="agent-label">{t.access.snippets}</span>
          <SnippetPicker picks={snippetPicks} setPicks={setSnippetPicks} />
        </div>
      )}
      <div className="agent-group">
        <span className="agent-label">{t.access.ttl}</span>
        <Segmented className="segmented-fill" value={ttl ?? ("" as AgentTtl)} onChange={setTtl} options={TTLS.map((v) => ({ value: v, label: t.ttl[v] }))} />
      </div>
    </Modal>
  );
}

/** What an agent ran in its session, under the terminal: the last command, the rest on a click. */
export function AgentRuns({ sessionId, agent }: { sessionId: string; agent: string }) {
  const t = useT().agents;
  const [runs, setRuns] = useState<AgentRun[]>([]);
  const [open, setOpen] = useState(false);
  const [shown, setShown] = useState<number | null>(null);

  useEffect(() => {
    const load = () => void api.sessionRuns(sessionId).then(setRuns).catch(() => {});
    load();
    return api.onCoreEvent((e) => {
      if (e.name === "session.runs" && (e.data as { sessionId: string }).sessionId === sessionId) load();
    });
  }, [sessionId]);

  const last = runs[runs.length - 1];
  if (!last) return null;
  return (
    <div className={`agent-runs ${open ? "open" : ""}`}>
      {open && (
        <div className="agent-runs-list">
          {[...runs].reverse().map((r) => (
            <div key={r.id} className="agent-run">
              <button className="agent-run-head" onClick={() => setShown((s) => (s === r.id ? null : r.id))} aria-expanded={shown === r.id}>
                <RunState run={r} />
                <span className="agent-run-cmd mono">{r.command}</span>
                <span className="muted small">{formatAgo(r.startedAt)}</span>
              </button>
              {shown === r.id && <pre className="agent-run-output mono">{r.output || t.runs.noOutput}</pre>}
            </div>
          ))}
        </div>
      )}
      <button className="agent-runs-bar" onClick={() => setOpen((o) => !o)} aria-expanded={open}>
        <Bot size={14} className="agent-icon" />
        <span className="agent-runs-who">{agent}</span>
        <RunState run={last} />
        <span className="agent-run-cmd mono">{last.command}</span>
        {open ? <ChevronDown size={14} /> : <ChevronUp size={14} />}
      </button>
    </div>
  );
}

function RunState({ run }: { run: AgentRun }) {
  const t = useT().agents.runs;
  if (!run.finishedAt) return <Loader2 size={13} className="spin muted" aria-label={t.running} />;
  if (run.timedOut) return <span className="run-code err">{t.timedOut}</span>;
  if (run.exitStatus === 0) return <Check size={13} className="ok-text" aria-label="0" />;
  return <span className="run-code err">{run.exitStatus ?? "?"}</span>;
}

/** Settings: adding Detour's MCP server to the AI clients on this computer. */
export function McpClients() {
  const t = useT().agents.clients;
  const { toast } = useStore();
  const [clients, setClients] = useState<McpClient[]>([]);
  const [busy, setBusy] = useState<string | null>(null);
  const [bundle, setBundle] = useState<{ version: string; stale: boolean } | null>(null);

  useEffect(() => void api.mcpClients().then(setClients).catch(() => {}), []);
  useEffect(() => void api.mcpBundle().then(setBundle).catch(() => {}), []);

  const set = async (c: McpClient, on: boolean) => {
    setBusy(c.id);
    try {
      await api.mcpClientSet(c.id, on);
      setClients(await api.mcpClients());
      toast({ text: on ? t.added(c.name) : t.removed(c.name), tone: "success" });
    } catch (e) {
      toast({ text: errorText(e), tone: "error" });
    }
    setBusy(null);
  };

  if (!clients.length && !bundle?.stale) return null;
  return (
    <section className="settings-group">
      <h3 className="section-title">{t.title}</h3>
      {bundle?.stale && (
        <div className="banner warn">
          <TriangleAlert size={16} />
          <span className="grow">{t.bundleOld(bundle.version)}</span>
          <Button size="sm" variant="primary" onClick={() => void api.openInBrowser("https://github.com/INotSleep/Detour/releases/latest")}>
            {t.bundleGet}
          </Button>
        </div>
      )}
      {clients.map((c) => (
        <div key={c.id} className="setting">
          <span>{c.name}</span>
          <div className="mcp-client-actions">
            {c.added && c.current && <Check size={15} className="ok-text" aria-label={t.add} />}
            {c.added && <Button size="sm" variant="ghost" disabled={busy === c.id} onClick={() => void set(c, false)}>{t.remove}</Button>}
            {!(c.added && c.current) && (
              <Button size="sm" loading={busy === c.id} onClick={() => void set(c, true)}>
                {c.added ? t.update : t.add}
              </Button>
            )}
          </div>
        </div>
      ))}
    </section>
  );
}
