import { useEffect, useState, type KeyboardEvent } from "react";
import { Bot, Code, Download, Ellipsis, Folder, FolderSync, Heart, History, Info, Keyboard, Lock, Pencil, Play, Plus, RefreshCw, SlidersHorizontal, SquareTerminal, Trash2, type LucideIcon } from "lucide-react";
import { languages, locale, useT } from "../i18n";
import { api, errorText, isCoreError } from "../lib/api";
import { uid, useStore } from "../lib/store";
import { hasTag, isFor, parseTags } from "../lib/tags";
import { atLeast, writable } from "../lib/teams";
import { ShortcutsSetting } from "./Shortcuts";
import type { AgentMark, Host, Snippet } from "../lib/types";
import { Button, Empty, Field, IconButton, Menu, Modal, PageHeader, PasswordInput, Segmented, Switch } from "./ui";
import { AgentsSettings, McpClients } from "./Agents";
import { AgentSnippetDialog } from "./SnippetPalette";
import { SyncSettings } from "./SyncSettings";
import { useEditors } from "./Editors";
import { ThemeSetting } from "./Themes";
import { terminalFont } from "../lib/fonts";
import { isNoReleases } from "../lib/updates";
import { RecordHistoryDialog } from "./TeamHistory";

/** Where people can support the project. */
const KOFI = "https://ko-fi.com/inotsleep";
const OS_LOGOS = "https://github.com/INotSleep/Detour/blob/main/src/assets/os/README.md";

/* ---------- snippets ---------- */

export function SnippetsView() {
  const { ws, vault, update, toast, connect } = useStore();
  const all = useT();
  const t = all.settings.snippets;
  const canCreate = writable(vault);
  const [editing, setEditing] = useState<Snippet | "new" | null>(null);
  const [historyOf, setHistoryOf] = useState<Snippet | null>(null);
  // A snippet an agent changed, before it first runs: its command, shown, and a yes.
  const [asking, setAsking] = useState<{ snippet: Snippet; hostId: string; mark: AgentMark } | null>(null);
  const run = async (s: Snippet, hostId: string) => {
    try {
      const mark = await api.snippetMark(s);
      if (mark) return setAsking({ snippet: s, hostId, mark });
    } catch (e) {
      return toast({ text: errorText(e), tone: "error" });
    }
    connect(hostId, s.command);
  };
  // A team keeps every version; the demo has no team history to show.
  const history = vault.kind === "team" && api.real;
  const snippets = ws.snippets.filter((s) => s.vaultId === vault.id);
  const hosts = ws.hosts.filter((h) => h.vaultId === vault.id);

  const remove = (s: Snippet) => {
    update((w) => ({ ...w, snippets: w.snippets.filter((x) => x.id !== s.id) }));
    toast({ text: t.removed(s.name), action: { label: t.restore, run: () => update((w) => ({ ...w, snippets: [...w.snippets, s] })) } });
  };

  return (
    <div className="page">
      <PageHeader title={t.title} count={snippets.length || undefined}>
        {canCreate && <Button variant="primary" icon={Plus} onClick={() => setEditing("new")}>{t.create}</Button>}
      </PageHeader>

      {snippets.length === 0 && <Empty icon={Code} title={t.empty} action={canCreate ? <Button variant="primary" icon={Plus} onClick={() => setEditing("new")}>{t.create}</Button> : undefined} />}

      <div className="rows">
        {snippets.map((s) => {
          const canEdit = atLeast(s.access, "edit");
          return (
          <div className="item-row" key={s.id} onDoubleClick={() => canEdit && setEditing(s)}>
            <span className="item-icon"><Code size={15} /></span>
            <div className="item-main">
              <span className="item-title">{s.name}</span>
              <span className="item-sub mono">{s.command}</span>
            </div>
            {!!s.tags?.length && <div className="item-tags">{s.tags.map((tag) => <span className="tag" key={tag}>{tag}</span>)}</div>}
            {s.byAgent && (
              <span className="agent-mark" title={t.byAgent(s.byAgent.agent)}>
                <Bot size={13} />
                {s.byAgent.agent}
              </span>
            )}
            <div className="row-actions visible">
              {hosts.length > 0 && <RunMenu snippet={s} hosts={hosts} run={(hostId) => void run(s, hostId)} />}
              {(canEdit || history) && (
                <Menu
                  trigger={(toggle, open) => <IconButton icon={Ellipsis} label={t.more} className={open ? "pressed" : ""} onClick={toggle} />}
                  items={[
                    ...(canEdit ? [{ label: all.common.edit, icon: Pencil, onSelect: () => setEditing(s) }] : []),
                    ...(history ? [{ label: all.teams.history.history, icon: History, onSelect: () => setHistoryOf(s) }] : []),
                    ...(canEdit ? [{ label: all.common.delete, icon: Trash2, danger: true, onSelect: () => remove(s) }] : []),
                  ]}
                />
              )}
            </div>
          </div>
          );
        })}
      </div>

      {editing && <SnippetDialog snippet={editing === "new" ? null : editing} onClose={() => setEditing(null)} />}
      {historyOf && <RecordHistoryDialog vault={vault} record={historyOf.id} name={historyOf.name} onClose={() => setHistoryOf(null)} />}
      {asking && (
        <AgentSnippetDialog
          snippet={asking.snippet}
          mark={asking.mark}
          onClose={() => setAsking(null)}
          onConfirm={() => {
            const { snippet, hostId } = asking;
            setAsking(null);
            void api.snippetAck(snippet).then(
              () => connect(hostId, snippet.command),
              (e) => toast({ text: errorText(e), tone: "error" }),
            );
          }}
        />
      )}
    </div>
  );
}

/** Where to run a snippet: the hosts it is for, and on request the vault's others. */
function RunMenu({ snippet, hosts, run }: { snippet: Snippet; hosts: Host[]; run: (hostId: string) => void }) {
  const t = useT().settings.snippets;
  const [all, setAll] = useState(false);
  const fitting = hosts.filter((h) => isFor(snippet, h));
  // For no host here: all of them, rather than a menu with nothing to run it on.
  const shown = all || fitting.length === 0 ? hosts : fitting;
  return (
    <Menu
      header={t.runOn}
      trigger={(toggle, open) => (
        <Button
          size="sm"
          icon={Play}
          className={open ? "pressed" : ""}
          onClick={() => {
            setAll(false);
            toggle();
          }}
        >
          {t.run}
        </Button>
      )}
      items={[
        ...shown.map((h) => ({ label: h.label, hint: h.online === false ? t.unavailable : undefined, onSelect: () => run(h.id) })),
        ...(shown.length < hosts.length ? [{ label: t.allHosts, sepBefore: true, keepOpen: true, onSelect: () => setAll(true) }] : []),
      ]}
    />
  );
}

function SnippetDialog({ snippet, onClose }: { snippet: Snippet | null; onClose: () => void }) {
  const { ws, vault, update, toast } = useStore();
  const all = useT();
  const t = all.settings.snippets;
  const [tags, setTags] = useState((snippet?.tags ?? []).join(", "));
  const picked = parseTags(tags);
  // The tags its hosts have: only those can match.
  const known = parseTags(ws.hosts.filter((h) => h.vaultId === vault.id).flatMap((h) => h.tags).join(",")).sort((a, b) => a.localeCompare(b));
  const pick = (tag: string) => setTags((hasTag(picked, tag) ? picked.filter((x) => !hasTag([x], tag)) : [...picked, tag]).join(", "));
  const [name, setName] = useState(snippet?.name ?? "");
  const [command, setCommand] = useState(snippet?.command ?? "");
  const valid = name.trim() && command.trim();

  const submit = () => {
    if (!valid) return;
    if (snippet) {
      update((w) => ({ ...w, snippets: w.snippets.map((s) => (s.id === snippet.id ? { ...s, name: name.trim(), command: command.trim(), tags: picked } : s)) }));
      toast({ text: t.saved, tone: "success" });
    } else {
      update((w) => ({ ...w, snippets: [...w.snippets, { id: uid("s"), vaultId: vault.id, name: name.trim(), command: command.trim(), tags: picked }] }));
      toast({ text: t.created(name.trim()), tone: "success" });
    }
    onClose();
  };

  return (
    <Modal
      title={snippet ? t.dialogTitle : t.newTitle}
      width={520}
      onClose={onClose}
      onSubmit={submit}
      footer={
        <>
          <Button type="button" variant="ghost" onClick={onClose}>{all.common.cancel}</Button>
          <Button type="submit" variant="primary" disabled={!valid}>{snippet ? all.common.save : all.common.create}</Button>
        </>
      }
    >
      <Field label={t.name}>
        <input className="input" value={name} onChange={(e) => setName(e.target.value)} placeholder={t.namePlaceholder} />
      </Field>
      <Field label={t.command}>
        <textarea
          className="input mono textarea"
          rows={3}
          value={command}
          onChange={(e) => setCommand(e.target.value)}
          onKeyDown={(e) => e.key === "Enter" && (e.ctrlKey || e.metaKey) && submit()}
          placeholder="sudo systemctl restart nginx"
          spellCheck={false}
        />
      </Field>
      <Field label={t.tags}>
        <input className="input" value={tags} onChange={(e) => setTags(e.target.value)} placeholder={t.anyHost} spellCheck={false} />
        {known.length > 0 && (
          <div className="tag-picks">
            {known.map((tag) => (
              <button type="button" key={tag} className={`chip tag-pick ${hasTag(picked, tag) ? "on" : ""}`} aria-pressed={hasTag(picked, tag)} onClick={() => pick(tag)}>
                {tag}
              </button>
            ))}
          </div>
        )}
      </Field>
    </Modal>
  );
}

/* ---------- settings ---------- */

type SettingsTab = "general" | "terminal" | "files" | "keyboard" | "sync" | "security" | "agents" | "about";
const SETTINGS_TAB = "detour.settingsTab";

export function SettingsView() {
  const { settings, setSettings, coreInfo, lock, update_: update, checkUpdate, installUpdate, toast } = useStore();
  const all = useT();
  const t = all.settings;
  const [changingMaster, setChangingMaster] = useState(false);
  const tabs: { id: SettingsTab; label: string; icon: LucideIcon }[] = [
    { id: "general", label: t.general, icon: SlidersHorizontal },
    { id: "terminal", label: t.terminal, icon: SquareTerminal },
    { id: "files", label: t.files, icon: Folder },
    { id: "keyboard", label: t.keyboard.title, icon: Keyboard },
    { id: "sync", label: all.sync.title, icon: FolderSync },
    ...(api.real ? [{ id: "security" as const, label: t.security, icon: Lock }] : []),
    { id: "agents", label: all.agents.settings.title, icon: Bot },
    { id: "about", label: t.about, icon: Info },
  ];
  const [picked, setPicked] = useState<SettingsTab>(() => (localStorage.getItem(SETTINGS_TAB) as SettingsTab | null) ?? "general");
  const tab = tabs.some((x) => x.id === picked) ? picked : "general";
  const pick = (id: SettingsTab) => {
    setPicked(id);
    localStorage.setItem(SETTINGS_TAB, id);
  };
  // Up and down move between the sections while the list has focus.
  const onNavKey = (e: KeyboardEvent<HTMLElement>) => {
    const i = tabs.findIndex((x) => x.id === tab);
    const to = e.key === "ArrowDown" ? i + 1 : e.key === "ArrowUp" ? i - 1 : -1;
    if (to < 0 || to >= tabs.length || !["ArrowDown", "ArrowUp"].includes(e.key)) return;
    e.preventDefault();
    pick(tabs[to].id);
    (e.currentTarget.children[to] as HTMLElement | undefined)?.focus();
  };

  return (
    <div className="page settings-page">
      <PageHeader title={t.title} />
      <div className="settings-layout">
        <nav className="settings-nav" role="tablist" aria-orientation="vertical" onKeyDown={onNavKey}>
          {tabs.map((x) => (
            <button key={x.id} role="tab" aria-selected={tab === x.id} tabIndex={tab === x.id ? 0 : -1} className={`settings-nav-item ${tab === x.id ? "active" : ""}`} onClick={() => pick(x.id)}>
              <x.icon size={15} />
              <span>{x.label}</span>
            </button>
          ))}
        </nav>

        <div className="settings-tab" role="tabpanel" key={tab}>
          {tab === "general" && (
            <section className="settings-group">
              <h3 className="section-title">{t.general}</h3>
              <ThemeSetting kind="app" />
              <div className="setting">
                <span>{t.language}</span>
                <select className="input input-sm" value={settings.language} onChange={(e) => setSettings({ language: e.target.value })}>
                  <option value="system">{t.languageSystem}</option>
                  {languages().map((l) => <option key={l.code} value={l.code}>{l.name}</option>)}
                </select>
              </div>
              <div className="setting">
                <span>{t.closeWindow}</span>
                <Segmented value={settings.closeQuits ? "quit" : "keep"} onChange={(v) => setSettings({ closeQuits: v === "quit" })} options={[{ value: "keep", label: t.closeKeep }, { value: "quit", label: t.closeQuit }]} />
              </div>
            </section>
          )}

          {tab === "terminal" && (
            <section className="settings-group">
              <h3 className="section-title">{t.terminal}</h3>
              <ThemeSetting kind="terminal" />
              <FontSetting />
              <div className="setting">
                <span>{t.fontSize}</span>
                <select className="input input-sm" value={settings.fontSize} onChange={(e) => setSettings({ fontSize: Number(e.target.value) })}>
                  {[11, 12, 13, 14, 15, 16, 18].map((n) => <option key={n} value={n}>{n}</option>)}
                </select>
              </div>
              <div className="setting">
                <span>{t.scrollback}</span>
                <select className="input input-sm" value={settings.scrollback} onChange={(e) => setSettings({ scrollback: Number(e.target.value) })}>
                  {[1000, 5000, 10000, 50000].map((n) => <option key={n} value={n}>{t.lines(n, n.toLocaleString(locale()))}</option>)}
                </select>
              </div>
              <div className="setting">
                <span>{t.clipboard}</span>
                <Segmented value={settings.clipboard} onChange={(clipboard) => setSettings({ clipboard })} options={[{ value: "ssh", label: t.clipboardSsh }, { value: "termius", label: t.clipboardTermius }]} />
              </div>
              <div className="setting">
                <span>{t.highlight}</span>
                <Switch label={t.highlight} checked={settings.highlight} onChange={(highlight) => setSettings({ highlight })} />
              </div>
            </section>
          )}

          {tab === "files" && (
            <section className="settings-group">
              <h3 className="section-title">{t.files}</h3>
              {!api.flatpak && (
                <div className="setting">
                  <span>{t.editWith}</span>
                  <EditorSetting />
                </div>
              )}
              <div className="setting">
                <span>{t.atOnce}</span>
                <Segmented value={String(settings.transfersAtOnce)} onChange={(v) => setSettings({ transfersAtOnce: Number(v) })} options={[1, 2, 4, 8].map((n) => ({ value: String(n), label: String(n) }))} />
              </div>
            </section>
          )}

          {tab === "keyboard" && <ShortcutsSetting />}

          {tab === "sync" && <SyncSettings />}

          {tab === "security" && api.real && (
            <section className="settings-group">
              <h3 className="section-title">{t.security}</h3>
              <div className="setting">
                <span>{t.masterPassword}</span>
                <Button size="sm" onClick={() => setChangingMaster(true)}>{t.change}</Button>
              </div>
              <div className="setting">
                <span>{t.autoLock}</span>
                <select className="input input-sm" value={settings.autoLockMinutes} onChange={(e) => setSettings({ autoLockMinutes: Number(e.target.value) })}>
                  <option value={5}>{t.minutes(5)}</option>
                  <option value={15}>{t.minutes(15)}</option>
                  <option value={60}>{t.hour}</option>
                  <option value={0}>{t.never}</option>
                </select>
              </div>
              <div className="setting">
                <span>{t.lockNow}</span>
                <Button size="sm" icon={Lock} onClick={() => void lock()}>{t.lock}</Button>
              </div>
            </section>
          )}

          {tab === "agents" && (
            <>
              {api.real && <CliSetting />}
              <AgentsSettings />
              <McpClients />
            </>
          )}

          {tab === "about" && (
            <section className="settings-group">
              <h3 className="section-title">{t.about}</h3>
              <div className="setting">
                <span>{t.version}</span>
                <span className="muted mono">{coreInfo ? `${coreInfo.coreVersion} · ${coreInfo.os}` : "0.7.3"}</span>
              </div>
              <div className="setting">
                <span>{t.support}</span>
                <Button size="sm" icon={Heart} onClick={() => void api.openInBrowser(KOFI).catch((e) => toast({ text: errorText(e), tone: "error" }))}>Ko-fi</Button>
              </div>
              <div className="setting">
                <span>{t.license}</span>
                <span className="muted mono selectable">AGPL-3.0 · github.com/INotSleep/Detour</span>
              </div>
              <div className="setting">
                <span>{t.osLogos}</span>
                <Button size="sm" onClick={() => void api.openInBrowser(OS_LOGOS).catch((e) => toast({ text: errorText(e), tone: "error" }))}>{t.osLogosAuthors}</Button>
              </div>
              {api.real && (
                <div className="setting">
                  <span>{t.log}</span>
                  <Button size="sm" onClick={() => void api.logTail(0).then((l) => api.openLocal(l.dir)).catch((e) => toast({ text: errorText(e), tone: "error" }))}>{t.openLog}</Button>
                </div>
              )}
              {api.real && !api.flatpak && (
                <>
                  <div className="setting">
                    <span>{t.updates}</span>
                    <div className="update-row">
                      {update.kind === "latest" && <span className="muted small">{t.latest}</span>}
                      {update.kind === "error" && <span className={`small ${isNoReleases(update.text) ? "muted" : "err-text"}`}>{update.text}</span>}
                      {update.kind === "installing" && <span className="muted small">{update.share === null ? t.downloading : t.downloadingShare(Math.round(update.share * 100))}</span>}
                      {update.kind === "available" && update.info.bySystem && <span className="small">{t.updateBySystem(update.info.version)}</span>}
                      {(update.kind === "available" && !update.info.bySystem) || update.kind === "installing" ? (
                        <Button size="sm" variant="primary" icon={Download} loading={update.kind === "installing"} onClick={() => void installUpdate()}>
                          {t.install(update.info.version)}
                        </Button>
                      ) : (
                        <Button size="sm" icon={RefreshCw} loading={update.kind === "checking"} onClick={() => void checkUpdate()}>{t.check}</Button>
                      )}
                    </div>
                  </div>
                  <div className="setting">
                    <span>{t.checkAtStart}</span>
                    <Switch label={t.checkAtStart} checked={settings.autoUpdate} onChange={(autoUpdate) => setSettings({ autoUpdate })} />
                  </div>
                </>
              )}
            </section>
          )}
        </div>
      </div>
      {changingMaster && <MasterPasswordDialog onClose={() => setChangingMaster(false)} />}
    </div>
  );
}

function MasterPasswordDialog({ onClose }: { onClose: () => void }) {
  const { toast } = useStore();
  const all = useT();
  const t = all.settings.master;
  const [current, setCurrent] = useState("");
  const [next, setNext] = useState("");
  const [repeat, setRepeat] = useState("");
  const [error, setError] = useState<{ field: "current" | "next" | "repeat"; text: string } | null>(null);
  const [busy, setBusy] = useState(false);

  const submit = async () => {
    if (busy) return;
    if (next.length < 8) return setError({ field: "next", text: t.minLength(8) });
    if (next !== repeat) return setError({ field: "repeat", text: t.mismatch });
    setBusy(true);
    try {
      await api.vaultChangeMasterPassword(current, next);
      toast({ text: t.changed, tone: "success" });
      onClose();
    } catch (e) {
      setBusy(false);
      setError(isCoreError(e) && e.kind === "wrongMasterPassword" ? { field: "current", text: errorText(e) } : { field: "next", text: errorText(e) });
    }
  };

  const err = (f: "current" | "next" | "repeat") => (error?.field === f ? error.text : null);
  const edit = (set: (v: string) => void) => (v: string) => {
    set(v);
    setError(null);
  };

  return (
    <Modal
      title={t.title}
      width={400}
      onClose={onClose}
      onSubmit={submit}
      footer={
        <>
          <Button type="button" variant="ghost" onClick={onClose}>{all.common.cancel}</Button>
          <Button type="submit" variant="primary" loading={busy} disabled={!current || !next}>{all.settings.change}</Button>
        </>
      }
    >
      <Field label={t.current} error={err("current")}>
        <PasswordInput value={current} onChange={edit(setCurrent)} invalid={!!err("current")} autoFocus />
      </Field>
      <Field label={t.next} error={err("next")}>
        <PasswordInput value={next} onChange={edit(setNext)} invalid={!!err("next")} />
      </Field>
      <Field label={t.repeat} error={err("repeat")}>
        <PasswordInput value={repeat} onChange={edit(setRepeat)} invalid={!!err("repeat")} />
      </Field>
    </Modal>
  );
}

/** The terminal's font: one of this computer's with characters all as wide, or the app's own choice. */
function FontSetting() {
  const t = useT().settings;
  const { settings, setSettings } = useStore();
  const [fonts, setFonts] = useState<string[]>([]);
  useEffect(() => void api.terminalFonts().then(setFonts, () => {}), []);
  const chosen = settings.fontFamily;
  // One taken off this computer stays listed while it is the one chosen.
  const list = chosen && !fonts.includes(chosen) ? [chosen, ...fonts] : fonts;
  return (
    <div className="setting">
      <span>{t.font}</span>
      <select className="input input-sm" value={chosen} style={{ fontFamily: terminalFont(chosen) }} onChange={(e) => setSettings({ fontFamily: e.target.value })}>
        <option value="" style={{ fontFamily: terminalFont("") }}>{t.fontDefault}</option>
        {list.map((f) => <option key={f} value={f} style={{ fontFamily: terminalFont(f) }}>{f}</option>)}
      </select>
    </div>
  );
}

/** What "Edit" opens files in: the system's app for each file, or one editor. */
function EditorSetting() {
  const t = useT().settings;
  const { settings, setSettings } = useStore();
  const installed = useEditors();
  const list = settings.editor && !installed.some((e) => e.path === settings.editor!.path) ? [settings.editor, ...installed] : installed;
  return (
    <select className="input input-sm" value={settings.editor?.path ?? ""} onChange={(e) => setSettings({ editor: list.find((x) => x.path === e.target.value) ?? null })}>
      <option value="">{t.defaultApp}</option>
      {list.map((e) => <option key={e.path} value={e.path}>{e.name}</option>)}
    </select>
  );
}

/** Settings: the `detour` command on the PATH, where the app puts it there itself (macOS). */
function CliSetting() {
  const t = useT().settings.cli;
  const { toast } = useStore();
  const [status, setStatus] = useState<{ canInstall: boolean; installed: boolean } | null>(null);
  const [busy, setBusy] = useState(false);
  useEffect(() => void api.cliStatus().then(setStatus).catch(() => {}), []);
  if (!status?.canInstall) return null;
  const install = async () => {
    setBusy(true);
    try {
      await api.cliInstall();
      setStatus(await api.cliStatus());
      toast({ text: t.done, tone: "success" });
    } catch (e) {
      toast({ text: errorText(e), tone: "error" });
    }
    setBusy(false);
  };
  return (
    <section className="settings-group">
      <h3 className="section-title">{t.title}</h3>
      <div className="setting">
        <span>{t.command}</span>
        {status.installed ? <span className="muted small">{t.installed}</span> : <Button size="sm" loading={busy} onClick={() => void install()}>{t.install}</Button>}
      </div>
    </section>
  );
}
