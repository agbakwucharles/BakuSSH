import { Empty, PageTitle, SearchInput, StateDot, Tabs, Toolbar, useLoad, Spinner, ErrorState } from "@/components/common";
import { Button, IconButton } from "@/components/ui/button";
import { Dialog } from "@/components/ui/dialog";
import { Checkbox, Field, Input, NumberInput, Select, Textarea } from "@/components/ui/form";
import { ContextMenu, Menu, type MenuItem } from "@/components/ui/menu";
import { api, AppError } from "@/lib/ipc";
import type { AuthType, Connection, Group, ImportResult } from "@/lib/types";
import { ago, blankConnection, cn, date } from "@/lib/utils";
import { askText, confirm, connect, fail, reloadConnections, toast, useApp } from "@/store/app";
import { open } from "@tauri-apps/plugin-dialog";
import { ChevronDown, ChevronRight, Ellipsis, FileDown, Folder, FolderPlus, History, Plus, Server, Star } from "lucide-react";
import { useState } from "react";

export function ConnectionForm({ initial, onClose }: { initial: Connection; onClose: () => void }) {
  const { connections, groups, settings } = useApp();
  const [c, setC] = useState(initial);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const up = (p: Partial<Connection>) => setC((v) => ({ ...v, ...p }));
  const save = async (thenConnect: boolean) => {
    setBusy(true);
    try {
      const saved = await api.saveConnection(c);
      await reloadConnections();
      onClose();
      if (thenConnect) await connect(saved.id);
    } catch (e) {
      setError(AppError.from(e).message);
      setBusy(false);
    }
  };
  const browse = async () => {
    const path = await open({ title: "Choose a private key", multiple: false });
    if (path) up({ keyPath: path });
  };
  return (
    <Dialog title={c.id ? "Edit connection" : "New connection"} onClose={onClose} width="max-w-2xl" footer={
      <>
        {c.id && <Button className="mr-auto" onClick={() => void api.forgetCredentials(c.id).then(() => toast("success", "Saved credentials were removed"), fail)}>Forget saved credentials</Button>}
        <Button onClick={onClose}>Cancel</Button>
        <Button disabled={busy} onClick={() => void save(false)}>Save</Button>
        <Button variant="primary" disabled={busy} onClick={() => void save(true)}>Save and connect</Button>
      </>
    }>
      <form className="grid grid-cols-6 gap-3" onSubmit={(e) => { e.preventDefault(); void save(false); }}>
        {error && <p role="alert" className="col-span-6 rounded-md border border-bad px-2.5 py-1.5 text-bad">{error}</p>}
        <Field label="Host name or IP address" className="col-span-4"><Input autoFocus value={c.host} onChange={(e) => up({ host: e.target.value })} placeholder="server.example.com" /></Field>
        <Field label="Port" className="col-span-2"><NumberInput min={1} max={65535} value={c.port} onChange={(v) => up({ port: v ?? 0 })} /></Field>
        <Field label="Username" className="col-span-3"><Input value={c.username} onChange={(e) => up({ username: e.target.value })} /></Field>
        <Field label="Display name (optional)" className="col-span-3"><Input value={c.name} onChange={(e) => up({ name: e.target.value })} /></Field>
        <Field label="Authentication" className="col-span-2">
          <Select value={c.authType} onChange={(e) => up({ authType: e.target.value as AuthType })}>
            <option value="password">Password</option><option value="key">Private key</option><option value="agent">SSH agent</option>
          </Select>
        </Field>
        <div className="col-span-4">
          {c.authType === "key" ? (
            <Field label="Private key file">
              <span className="flex gap-2"><Input value={c.keyPath ?? ""} onChange={(e) => up({ keyPath: e.target.value || null })} placeholder="~/.ssh/id_ed25519" /><Button onClick={() => void browse()}>Browse</Button></span>
            </Field>
          ) : (
            <p className="pt-5 text-xs text-muted">{c.authType === "password" ? "You are asked for the password when connecting, and can choose to save it in the system credential store then." : "Keys come from the running SSH agent. They never leave it."}</p>
          )}
        </div>
        <Field label="Folder" className="col-span-3">
          <Select value={c.groupId ?? ""} onChange={(e) => up({ groupId: e.target.value || null })}>
            <option value="">None</option>{groups.map((g) => <option key={g.id} value={g.id}>{g.name}</option>)}
          </Select>
        </Field>
        <Field label="Jump host" className="col-span-3">
          <Select value={c.jumpId ?? ""} onChange={(e) => up({ jumpId: e.target.value || null })}>
            <option value="">Connect directly</option>{connections.filter((x) => x.id !== c.id).map((x) => <option key={x.id} value={x.id}>{x.name}</option>)}
          </Select>
        </Field>
        <Field label="Timeout (seconds)" className="col-span-3"><NumberInput min={1} max={300} value={c.timeoutSecs} placeholder={`Default: ${settings?.connectTimeoutSecs ?? 15}`} onChange={(v) => up({ timeoutSecs: v })} /></Field>
        <Field label="Keepalive (seconds, 0 turns it off)" className="col-span-3"><NumberInput min={0} max={3600} value={c.keepaliveSecs} placeholder={`Default: ${settings?.keepaliveSecs ?? 30}`} onChange={(v) => up({ keepaliveSecs: v })} /></Field>
        <Field label="Notes" className="col-span-6"><Textarea rows={2} value={c.notes} onChange={(e) => up({ notes: e.target.value })} /></Field>
        <div className="col-span-6 flex gap-6">
          <Checkbox checked={c.autoReconnect} onChange={(v) => up({ autoReconnect: v })}>Reconnect when the connection drops</Checkbox>
          <Checkbox checked={c.favorite} onChange={(v) => up({ favorite: v })}>Favorite</Checkbox>
        </div>
        <button type="submit" hidden />
      </form>
    </Dialog>
  );
}

function ImportDialog({ onClose }: { onClose: () => void }) {
  const [path, setPath] = useState<string | null>(null);
  const [result, setResult] = useState<ImportResult | null>(null);
  const [chosen, setChosen] = useState<Set<string>>(new Set());
  const [error, setError] = useState<string | null>(null);
  const read = async (p: string | null) => {
    try {
      const r = await api.readSshConfig(p);
      setPath(p);
      setResult(r);
      setChosen(new Set(r.hosts.map((h) => h.alias)));
      setError(null);
    } catch (e) {
      setError(AppError.from(e).message);
    }
  };
  const pick = async () => {
    const p = await open({ title: "Choose an SSH config file", multiple: false });
    if (p) await read(p);
  };
  const run = async () => {
    try {
      const n = await api.importSshConfig(path, [...chosen]);
      await reloadConnections();
      toast("success", `Imported ${n} connection${n === 1 ? "" : "s"}`);
      onClose();
    } catch (e) {
      setError(AppError.from(e).message);
    }
  };
  return (
    <Dialog title="Import from OpenSSH" onClose={onClose} footer={
      <><Button onClick={onClose}>Cancel</Button><Button variant="primary" disabled={!chosen.size} onClick={() => void run()}>Import {chosen.size || ""}</Button></>
    }>
      <div className="mb-3 flex gap-2"><Button onClick={() => void read(null)}>Read ~/.ssh/config</Button><Button onClick={() => void pick()}>Choose another file</Button></div>
      {error && <p role="alert" className="text-bad">{error}</p>}
      {result && (result.hosts.length ? (
        <ul className="max-h-72 divide-y overflow-auto rounded-md border">
          {result.hosts.map((h) => (
            <li key={h.alias} className="flex items-center gap-2 px-2.5 py-1.5">
              <Checkbox checked={chosen.has(h.alias)} onChange={(v) => setChosen((s) => { const n = new Set(s); if (v) n.add(h.alias); else n.delete(h.alias); return n; })}>{h.alias}</Checkbox>
              <span className="ml-auto truncate text-xs text-muted">{h.connection.username}@{h.connection.host}:{h.connection.port}{h.jump && ` via ${h.jump}`}</span>
            </li>
          ))}
        </ul>
      ) : <p className="text-muted">This file has no named hosts.</p>)}
      {result?.warnings.map((w) => <p key={w} className="mt-2 text-xs text-warn">{w}</p>)}
    </Dialog>
  );
}

function HistoryList() {
  const { data, error, reload } = useLoad(api.history);
  if (error) return <ErrorState error={error} retry={() => void reload()} />;
  if (!data) return <Spinner />;
  if (!data.length) return <Empty icon={History} title="No connections yet">Every connection attempt is listed here, on this computer only.</Empty>;
  return (
    <div className="h-full overflow-auto">
      <div className="flex justify-end p-2"><Button size="sm" onClick={() => void api.clearHistory().then(reload, fail)}>Clear history</Button></div>
      <table className="w-full"><tbody>
        {data.map((h) => (
          <tr key={h.id} className="border-t border-line/60">
            <td className="px-3 py-1 text-muted">{date(h.startedAt)}</td><td className="px-3 font-mono text-xs">{h.label}</td>
            <td className={cn("px-3 capitalize", h.outcome === "failed" && "text-bad", h.outcome === "lost" && "text-warn")}>{h.outcome}</td>
            <td className="selectable max-w-md truncate px-3 text-muted" title={h.detail}>{h.detail}</td>
          </tr>
        ))}
      </tbody></table>
    </div>
  );
}

export function Connections() {
  const { connections, groups, sessions, settings, info } = useApp();
  const [q, setQ] = useState("");
  const [tab, setTab] = useState<"all" | "favorites" | "history">("all");
  const [editing, setEditing] = useState<Connection | null>(null);
  const [importing, setImporting] = useState(false);
  const [closed, setClosed] = useState<Set<string>>(new Set());
  const fresh = () => setEditing(blankConnection(settings?.defaultPort, settings?.defaultUsername || info?.username));
  const shown = connections.filter((c) => (tab !== "favorites" || c.favorite) && `${c.name} ${c.username}@${c.host} ${c.notes}`.toLowerCase().includes(q.toLowerCase()));

  const act = (p: Promise<unknown>) => void p.then(reloadConnections).catch(fail);
  const remove = async (c: Connection) => {
    if (await confirm({ title: `Delete ${c.name}?`, body: "Its tunnels, sync profiles and saved credentials are deleted too.", confirm: "Delete", danger: true })) act(api.deleteConnection(c.id));
  };
  const nameGroup = async (g: Group | null, parentId: string | null = null) => {
    const name = await askText({ title: g ? "Rename folder" : "New folder", confirm: "Save", input: { label: "Name", value: g?.name } });
    if (name) act(api.saveGroup({ id: g?.id ?? "", name, parentId: g ? g.parentId : parentId }));
  };
  const removeGroup = async (g: Group) => {
    if (await confirm({ title: `Delete the folder ${g.name}?`, body: "Its connections are kept and move to the top level.", confirm: "Delete" })) act(api.deleteGroup(g.id));
  };

  const row = (c: Connection, depth: number) => {
    const items: MenuItem[] = [
      { label: "Connect", run: () => void connect(c.id) }, { label: "Open terminal", run: () => void connect(c.id, "terminal") }, { label: "Browse files", run: () => void connect(c.id, "files") }, "-",
      { label: "Edit", run: () => setEditing(c) }, { label: "Duplicate", run: () => act(api.duplicateConnection(c.id)) }, "-",
      { label: "Delete", danger: true, run: () => void remove(c) },
    ];
    return (
      <ContextMenu key={c.id} items={items}>
        <div role="row" tabIndex={0} onDoubleClick={() => void connect(c.id)} onKeyDown={(e) => e.key === "Enter" && e.target === e.currentTarget && void connect(c.id)}
          style={{ paddingLeft: 12 + depth * 18 }} className="group grid h-9 grid-cols-[auto_minmax(0,1.2fr)_minmax(0,1.4fr)_minmax(0,.8fr)_6rem_auto] items-center gap-3 border-b border-line/60 pr-3 hover:bg-raised/60">
          <StateDot session={sessions[c.id]} />
          <span className="truncate font-medium">{c.name}</span>
          <span className="truncate font-mono text-xs text-muted">{c.username}@{c.host}{c.port !== 22 && `:${c.port}`}</span>
          <span className="truncate text-xs text-muted">{c.jumpId ? `via ${connections.find((x) => x.id === c.jumpId)?.name ?? "jump host"}` : { password: "Password", key: "Private key", agent: "SSH agent" }[c.authType]}</span>
          <span className="text-xs text-muted">{ago(c.lastConnectedAt)}</span>
          <span className="flex items-center gap-1">
            <IconButton label={c.favorite ? "Remove from favorites" : "Add to favorites"} size="iconSm" onClick={() => act(api.saveConnection({ ...c, favorite: !c.favorite }))}><Star className={cn(c.favorite && "fill-current text-accent-text")} /></IconButton>
            <Button size="sm" onClick={() => void connect(c.id)}>Connect</Button>
            <Menu items={items}><IconButton label={`More actions for ${c.name}`} size="iconSm"><Ellipsis /></IconButton></Menu>
          </span>
        </div>
      </ContextMenu>
    );
  };
  const tree = (parent: string | null, depth: number, seen: string[]): React.ReactNode => (
    <>
      {groups.filter((g) => g.parentId === parent && !seen.includes(g.id)).map((g) => (
        <div key={g.id}>
          <div style={{ paddingLeft: 8 + depth * 18 }} className="flex h-8 items-center gap-1.5 border-b border-line/60 bg-panel pr-3">
            <button type="button" aria-expanded={!closed.has(g.id)} className="flex flex-1 items-center gap-1.5 text-left font-medium"
              onClick={() => setClosed((s) => { const n = new Set(s); if (!n.delete(g.id)) n.add(g.id); return n; })}>
              {closed.has(g.id) ? <ChevronRight className="size-3.5" /> : <ChevronDown className="size-3.5" />}<Folder className="size-3.5 text-muted" />{g.name}
              <span className="text-xs font-normal text-muted">{connections.filter((c) => c.groupId === g.id).length}</span>
            </button>
            <Menu items={[{ label: "Rename", run: () => void nameGroup(g) }, { label: "New folder inside", run: () => void nameGroup(null, g.id) }, { label: "Delete", danger: true, run: () => void removeGroup(g) }]}><IconButton label={`Actions for ${g.name}`} size="iconSm"><Ellipsis /></IconButton></Menu>
          </div>
          {!closed.has(g.id) && tree(g.id, depth + 1, [...seen, g.id])}
        </div>
      ))}
      {shown.filter((c) => c.groupId === parent).map((c) => row(c, depth))}
    </>
  );

  return (
    <div className="flex h-full flex-col">
      <Toolbar>
        <PageTitle>Connections</PageTitle>
        <Tabs label="Connection lists" value={tab} onChange={setTab} tabs={[{ id: "all", label: "All", count: connections.length }, { id: "favorites", label: "Favorites" }, { id: "history", label: "History" }]} />
        <span className="ml-auto" />
        {tab !== "history" && <SearchInput value={q} onChange={setQ} placeholder="Filter connections" />}
        <IconButton label="New folder" onClick={() => void nameGroup(null)}><FolderPlus /></IconButton>
        <Button onClick={() => setImporting(true)}><FileDown />Import</Button>
        <Button variant="primary" onClick={fresh}><Plus />New connection</Button>
      </Toolbar>
      <div className="min-h-0 flex-1 overflow-auto">
        {tab === "history" ? <HistoryList /> : !connections.length && !groups.length ? (
          <Empty icon={Server} title="No saved connections" action={<><Button variant="primary" onClick={fresh}><Plus />New connection</Button><Button onClick={() => setImporting(true)}><FileDown />Import from OpenSSH</Button></>}>
            Save a server here, or type user@host in the bar above to connect without saving.
          </Empty>
        ) : q || tab === "favorites" ? (shown.length ? shown.map((c) => row(c, 0)) : <Empty icon={Server} title="Nothing matches" />) : tree(null, 0, [])}
      </div>
      {editing && <ConnectionForm initial={editing} onClose={() => setEditing(null)} />}
      {importing && <ImportDialog onClose={() => setImporting(false)} />}
    </div>
  );
}
