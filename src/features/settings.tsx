import { PageTitle, Toolbar, useLoad } from "@/components/common";
import { Button } from "@/components/ui/button";
import { Checkbox, Input, NumberInput, Select, Switch, Textarea } from "@/components/ui/form";
import { api } from "@/lib/ipc";
import { ACTIONS, bindings, chord, pretty, type ActionId } from "@/lib/keys";
import { TERMINAL_THEMES } from "@/lib/themes";
import type { Settings } from "@/lib/types";
import { cn, omit } from "@/lib/utils";
import { confirm, fail, reloadConnections, saveSettings, toast, useApp } from "@/store/app";
import { open } from "@tauri-apps/plugin-dialog";
import { useState, type ReactNode } from "react";

const SECTIONS = ["Appearance", "Terminal", "Connections", "Monitoring", "Files", "Security", "Shortcuts", "Data"] as const;

function Row({ label, hint, children }: { label: string; hint?: string; children: ReactNode }) {
  return <div className="flex min-h-11 items-center justify-between gap-8 border-b border-line/60 py-2"><div className="min-w-0"><p>{label}</p>{hint && <p className="max-w-lg text-xs text-muted">{hint}</p>}</div><div className="flex shrink-0 items-center gap-2">{children}</div></div>;
}

/** Text and numbers are saved when the field is left, not on every key. */
function TextRow({ label, hint, value, onSave, placeholder }: { label: string; hint?: string; value: string; onSave: (v: string) => void; placeholder?: string }) {
  const [v, setV] = useState(value);
  return <Row label={label} hint={hint}><Input aria-label={label} className="w-80" value={v} placeholder={placeholder} onChange={(e) => setV(e.target.value)} onBlur={() => v !== value && onSave(v)} /></Row>;
}
function NumberRow({ label, hint, value, onSave, min, max, unit }: { label: string; hint?: string; value: number; onSave: (v: number) => void; min: number; max: number; unit?: string }) {
  const [v, setV] = useState<number | null>(value);
  return <Row label={label} hint={hint}><NumberInput aria-label={label} className="w-24 text-right" min={min} max={max} value={v} onChange={setV} onBlur={() => { const n = Math.max(min, v ?? value); setV(n); if (n !== value) onSave(n); }} />{unit && <span className="w-14 text-xs text-muted">{unit}</span>}</Row>;
}

function Shortcuts({ s }: { s: Settings }) {
  const [recording, setRecording] = useState<ActionId | null>(null);
  const change = (id: ActionId, keys: string | null) => {
    const others = omit(s.keybindings, id);
    void saveSettings({ keybindings: keys === null ? others : { ...others, [id]: keys } });
  };
  return (
    <>
      {(Object.keys(ACTIONS) as ActionId[]).map((id) => {
        const keys = s.keybindings[id] ?? ACTIONS[id].keys;
        return (
          <Row key={id} label={ACTIONS[id].label}>
            <button type="button" data-recording={recording === id || undefined} className={cn("h-7 min-w-32 rounded-md border bg-bg px-2 font-mono text-xs", recording === id && "border-accent")} onClick={() => setRecording(id)} onBlur={() => setRecording(null)}
              onKeyDown={(e) => {
                if (recording !== id) return;
                e.preventDefault();
                e.stopPropagation();
                if (e.key === "Escape") return setRecording(null);
                const c = chord(e.nativeEvent);
                if (!c) return;
                if (!/mod|ctrl|alt|meta/.test(c) && !/^f\d+$/.test(c)) return toast("warning", "Include Ctrl, Alt or Command so the shortcut does not block typing.");
                const used = bindings(s.keybindings).get(c);
                if (used && used !== id) return toast("warning", `Already used for "${ACTIONS[used].label}"`);
                change(id, c);
                setRecording(null);
              }}>{recording === id ? "Press keys…" : pretty(keys)}</button>
            <Button size="sm" disabled={s.keybindings[id] === undefined} onClick={() => change(id, null)}>Reset</Button>
          </Row>
        );
      })}
    </>
  );
}

function KnownHosts() {
  const { data, reload } = useLoad(api.knownHosts);
  const remove = async (host: string) => { if (await confirm({ title: `Forget ${host}?`, body: "You will be asked to check its fingerprint on the next connection.", confirm: "Forget" })) await api.removeKnownHost(host).then(reload, fail); };
  return (
    <div className="py-3">
      <p className="font-medium">Trusted host keys</p>
      <p className="mb-2 text-xs text-muted">Keys you accepted in BakuSSH. Keys in ~/.ssh/known_hosts are honored too, and that file is never changed.</p>
      {data?.length ? <ul className="divide-y rounded-md border">{data.map((h) => <li key={h.host + h.keyType} className="flex items-center gap-3 px-2.5 py-1.5"><span className="selectable font-mono text-xs">{h.host}</span><span className="text-xs text-muted">{h.keyType}</span><span className="selectable min-w-0 flex-1 truncate font-mono text-xs text-muted">{h.fingerprint}</span><Button size="sm" onClick={() => void remove(h.host)}>Forget</Button></li>)}</ul> : <p className="text-muted">No keys saved yet.</p>}
    </div>
  );
}

function Data() {
  const info = useApp((s) => s.info);
  const [withConnections, setWith] = useState(false);
  const bring = async () => {
    const path = await open({ multiple: false, filters: [{ name: "BakuSSH configuration", extensions: ["json"] }] });
    if (!path || !(await confirm({ title: "Import this configuration?", body: "Your current settings are replaced, except the local shell and external editor. Snippets and connections are added or updated.", confirm: "Import" }))) return;
    try {
      toast("success", await api.importConfig(path));
      useApp.setState({ settings: await api.settings() });
      await reloadConnections();
    } catch (e) { fail(e); }
  };
  return (
    <>
      <Row label="Export configuration" hint="Settings and snippets. Passwords, passphrases and keys are never included."><Checkbox checked={withConnections} onChange={setWith}>Include connections</Checkbox><Button onClick={() => void api.exportConfig(withConnections).then((ok) => { if (ok) toast("success", "Configuration exported"); }, fail)}>Export</Button></Row>
      <Row label="Import configuration"><Button onClick={() => void bring()}>Import</Button></Row>
      <Row label="Data folder" hint={info?.dataDir}><span /></Row><Row label="Log folder" hint={info?.logDir}><span /></Row>
      <Row label="Version" hint="Free software under the MIT License, by TechWithBaku. No account, telemetry or cloud service.">{info?.version}</Row>
    </>
  );
}

export function SettingsPage() {
  const s = useApp((x) => x.settings);
  const [section, setSection] = useState<(typeof SECTIONS)[number]>("Appearance");
  if (!s) return null;
  const save = (p: Partial<Settings>) => void saveSettings(p);
  const toggle = (label: string, key: { [K in keyof Settings]: Settings[K] extends boolean ? K : never }[keyof Settings], hint?: string) => <Row label={label} hint={hint}><Switch label={label} checked={s[key]} onChange={(v) => save({ [key]: v })} /></Row>;
  const body: Record<(typeof SECTIONS)[number], ReactNode> = {
    Appearance: <><Row label="Theme"><Select aria-label="Theme" value={s.theme} onChange={(e) => save({ theme: e.target.value as Settings["theme"] })}><option value="dark">Dark</option><option value="light">Light</option><option value="system">Match system</option></Select></Row>{toggle("System notifications", "notifications", "Shown for finished transfers and alerts while BakuSSH is in the background.")}</>,
    Terminal: <><Row label="Color scheme"><Select aria-label="Color scheme" value={s.terminalTheme} onChange={(e) => save({ terminalTheme: e.target.value })}>{Object.entries(TERMINAL_THEMES).map(([k, v]) => <option key={k} value={k}>{v.label}</option>)}</Select></Row><TextRow label="Font" value={s.terminalFontFamily} onSave={(v) => save({ terminalFontFamily: v })} /><NumberRow label="Font size" value={s.terminalFontSize} min={8} max={32} unit="px" onSave={(v) => save({ terminalFontSize: v })} /><NumberRow label="Scrollback" hint="Lines kept for each terminal. Large values use more memory." value={s.terminalScrollback} min={100} max={200000} unit="lines" onSave={(v) => save({ terminalScrollback: v })} />{toggle("Blinking cursor", "terminalCursorBlink")}{toggle("Copy on select", "copyOnSelect")}<TextRow label="Local shell" hint="Leave empty to use your default shell." placeholder="/bin/zsh" value={s.defaultShell} onSave={(v) => save({ defaultShell: v })} /></>,
    Connections: <><TextRow label="Default username" value={s.defaultUsername} onSave={(v) => save({ defaultUsername: v })} /><NumberRow label="Default port" value={s.defaultPort} min={1} max={65535} onSave={(v) => save({ defaultPort: v })} /><NumberRow label="Connection timeout" value={s.connectTimeoutSecs} min={3} max={300} unit="seconds" onSave={(v) => save({ connectTimeoutSecs: v })} /><NumberRow label="Keepalive interval" hint="0 turns keepalive off." value={s.keepaliveSecs} min={0} max={3600} unit="seconds" onSave={(v) => save({ keepaliveSecs: v })} /><NumberRow label="Reconnection attempts" value={s.reconnectAttempts} min={0} max={50} onSave={(v) => save({ reconnectAttempts: v })} /><NumberRow label="Disconnect when idle" hint="Applies to servers without open terminals, tunnels, transfers or logs. 0 keeps them connected." value={s.idleTimeoutMins} min={0} max={1440} unit="minutes" onSave={(v) => save({ idleTimeoutMins: v })} /></>,
    Monitoring: <><NumberRow label="Refresh interval" value={s.monitorIntervalSecs} min={2} max={300} unit="seconds" onSave={(v) => save({ monitorIntervalSecs: v })} />{toggle("Keep history on this computer", "monitorStore", "Stores readings of saved servers while they are connected.")}<NumberRow label="Keep history for" value={s.monitorRetentionDays} min={1} max={365} unit="days" onSave={(v) => save({ monitorRetentionDays: v })} />{toggle("Resource alerts", "alertsEnabled", "Warns after three readings in a row above a limit.")}<NumberRow label="CPU limit" value={s.alertCpu} min={1} max={100} unit="%" onSave={(v) => save({ alertCpu: v })} /><NumberRow label="Memory limit" value={s.alertMemory} min={1} max={100} unit="%" onSave={(v) => save({ alertMemory: v })} /><NumberRow label="Disk limit" value={s.alertDisk} min={1} max={100} unit="%" onSave={(v) => save({ alertDisk: v })} /></>,
    Files: <>{toggle("Show hidden files", "showHidden")}<NumberRow label="Transfers at the same time" value={s.transferConcurrency} min={1} max={8} onSave={(v) => save({ transferConcurrency: v })} /><Row label="Skip in folder transfers" hint="One pattern per line, for example node_modules or *.tmp."><Textarea aria-label="Skip in folder transfers" rows={4} className="w-80" defaultValue={s.transferExclusions.join("\n")} onBlur={(e) => save({ transferExclusions: e.target.value.split("\n").map((x) => x.trim()).filter(Boolean) })} /></Row><TextRow label="External editor" hint="A program name or path. On macOS also an app such as /Applications/Zed.app. Empty uses the system text editor on macOS and Windows; Linux needs a choice here." placeholder="code" value={s.externalEditor} onSave={(v) => save({ externalEditor: v })} /></>,
    Security: <>{toggle("Offer to save passwords", "saveCredentials", "Saved in the system credential store, never in BakuSSH's own files.")}<Row label="Log detail" hint="Logs stay on this computer and have credentials removed."><Select aria-label="Log detail" value={s.logLevel} onChange={(e) => save({ logLevel: e.target.value as Settings["logLevel"] })}><option value="error">Errors only</option><option value="warn">Warnings</option><option value="info">Normal</option><option value="debug">Detailed</option></Select></Row><KnownHosts /></>,
    Shortcuts: <Shortcuts s={s} />, Data: <Data />,
  };
  return (
    <div className="flex h-full flex-col">
      <Toolbar><PageTitle>Settings</PageTitle></Toolbar>
      <div className="flex min-h-0 flex-1">
        <nav aria-label="Settings sections" className="w-44 shrink-0 border-r p-1.5">{SECTIONS.map((x) => <button key={x} type="button" aria-current={section === x} onClick={() => setSection(x)} className={cn("block h-7 w-full rounded-md px-2 text-left text-muted hover:bg-raised", section === x && "bg-raised font-medium text-fg")}>{x}</button>)}</nav>
        <div key={section} className="min-w-0 flex-1 overflow-auto px-5 py-2"><div className="max-w-3xl">{body[section]}</div></div>
      </div>
    </div>
  );
}
