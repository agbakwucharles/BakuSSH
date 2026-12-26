import { Badge, Empty, PageTitle, Toolbar } from "@/components/common";
import { Button, IconButton } from "@/components/ui/button";
import { Dialog } from "@/components/ui/dialog";
import { Field, Input, NumberInput, Select } from "@/components/ui/form";
import { Menu } from "@/components/ui/menu";
import { api, AppError } from "@/lib/ipc";
import type { Tunnel, TunnelKind } from "@/lib/types";
import { confirm, fail, isConnected, useApp } from "@/store/app";
import { Cable, Ellipsis, Play, Plus, Square } from "lucide-react";
import { useCallback, useEffect, useState } from "react";

const KIND: Record<TunnelKind, { label: string; hint: string }> = {
  local: { label: "Local", hint: "A port on this computer leads to an address the server can reach." }, remote: { label: "Remote", hint: "A port on the server leads to an address this computer can reach." }, dynamic: { label: "Dynamic (SOCKS)", hint: "A SOCKS5 proxy on this computer sends traffic out through the server." },
};
const isLoopback = (h: string) => h === "localhost" || h === "::1" || h.startsWith("127.");

function Editor({ initial, onDone }: { initial: Tunnel; onDone: (changed: boolean) => void }) {
  const connections = useApp((s) => s.connections);
  const [t, setT] = useState(initial);
  const [error, setError] = useState<string | null>(null);
  const up = (p: Partial<Tunnel>) => setT((v) => ({ ...v, ...p }));
  const save = async () => {
    try {
      if (t.kind !== "remote") {
        try { await api.checkPort(t.bindHost, t.bindPort); } catch (e) {
          if (!(await confirm({ title: "This port cannot be used right now", body: `${AppError.from(e).message}\n\nSave the tunnel anyway?`, confirm: "Save anyway" }))) return;
        }
      }
      await api.saveTunnel(t);
      onDone(true);
    } catch (e) { setError(AppError.from(e).message); }
  };
  return (
    <Dialog title={t.id ? "Edit tunnel" : "New tunnel"} onClose={() => onDone(false)} footer={<><Button onClick={() => onDone(false)}>Cancel</Button><Button variant="primary" disabled={!t.connectionId} onClick={() => void save()}>Save</Button></>}>
      <div className="grid grid-cols-6 gap-3">
        {error && <p role="alert" className="col-span-6 text-bad">{error}</p>}
        <Field label="Type" className="col-span-6" hint={KIND[t.kind].hint}><Select value={t.kind} onChange={(e) => up({ kind: e.target.value as TunnelKind })}>{Object.entries(KIND).map(([k, v]) => <option key={k} value={k}>{v.label}</option>)}</Select></Field>
        <Field label="Server" className="col-span-3"><Select value={t.connectionId} onChange={(e) => up({ connectionId: e.target.value })}><option value="">Choose a server</option>{connections.map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}</Select></Field>
        <Field label="Name (optional)" className="col-span-3"><Input value={t.name} onChange={(e) => up({ name: e.target.value })} /></Field>
        <Field label={t.kind === "remote" ? "Listen on (server)" : "Listen on (this computer)"} className="col-span-4"><Input value={t.bindHost} onChange={(e) => up({ bindHost: e.target.value })} /></Field>
        <Field label="Port" className="col-span-2"><NumberInput min={1} max={65535} value={t.bindPort || null} onChange={(v) => up({ bindPort: v ?? 0 })} /></Field>
        {!isLoopback(t.bindHost) && <p className="col-span-6 text-xs text-warn">Other computers on the network will be able to use this port. Use 127.0.0.1 to keep it private.</p>}
        {t.kind !== "dynamic" && <><Field label={t.kind === "remote" ? "Forward to (from this computer)" : "Forward to (from the server)"} className="col-span-4"><Input value={t.targetHost} onChange={(e) => up({ targetHost: e.target.value })} /></Field><Field label="Port" className="col-span-2"><NumberInput min={1} max={65535} value={t.targetPort || null} onChange={(v) => up({ targetPort: v ?? 0 })} /></Field></>}
      </div>
    </Dialog>
  );
}

export function Tunnels() {
  const { tunnels: states, connections, sessions } = useApp();
  const [list, setList] = useState<Tunnel[] | null>(null);
  const [editing, setEditing] = useState<Tunnel | null>(null);
  const [starting, setStarting] = useState<string | null>(null);
  const load = useCallback(() => void api.tunnels().then(setList, fail), []);
  useEffect(load, [load]);
  const fresh = () => setEditing({ id: "", name: "", connectionId: Object.values(sessions).find((s) => s.saved && isConnected(s))?.id ?? connections[0]?.id ?? "", kind: "local", bindHost: "127.0.0.1", bindPort: 8080, targetHost: "127.0.0.1", targetPort: 80 });
  const start = async (t: Tunnel) => {
    setStarting(t.id);
    try {
      if (!isConnected(sessions[t.connectionId])) {
        await api.connect(t.connectionId);
        await new Promise<void>((done, bad) => {
          const stop = useApp.subscribe((s) => {
            const st = s.sessions[t.connectionId]?.state;
            if (st?.status === "connected") { stop(); done(); }
            else if (st?.status === "failed") { stop(); bad(new AppError(st.error.kind, st.error.message)); }
            else if (st?.status === "disconnected") { stop(); bad(new AppError("cancelled", "Cancelled")); }
          });
        });
      }
      await api.startTunnel(t.id);
    } catch (e) { fail(e); } finally { setStarting(null); }
  };
  const remove = async (t: Tunnel) => { if (await confirm({ title: `Delete ${t.name}?`, confirm: "Delete" })) await api.deleteTunnel(t.id).then(load, fail); };
  const canAdd = connections.length > 0;
  return (
    <div className="flex h-full flex-col">
      <Toolbar><PageTitle>SSH Tunnels</PageTitle><Button className="ml-auto" variant="primary" disabled={!canAdd} onClick={fresh}><Plus />New tunnel</Button></Toolbar>
      <div className="min-h-0 flex-1 overflow-auto">
        {!list ? null : !list.length ? <Empty icon={Cable} title="No tunnels" action={canAdd && <Button variant="primary" onClick={fresh}><Plus />New tunnel</Button>}>{canAdd ? "Reach a private database or web page through a server you can log in to." : "Save a connection first. Tunnels run through it."}</Empty> : list.map((t) => {
          const st = states[t.id];
          const on = st?.status === "active" || st?.status === "waiting";
          return (
            <div key={t.id} className="grid grid-cols-[minmax(0,1fr)_8rem_minmax(0,1.6fr)_minmax(0,1fr)_auto] items-center gap-3 border-b border-line/60 px-3 py-2">
              <div className="min-w-0"><p className="truncate font-medium">{t.name}</p><p className="truncate text-xs text-muted">{connections.find((c) => c.id === t.connectionId)?.name}</p></div>
              <span className="text-xs text-muted">{KIND[t.kind].label}</span>
              <span className="selectable truncate font-mono text-xs">{t.bindHost}:{t.bindPort}{t.kind !== "dynamic" && ` → ${t.targetHost}:${t.targetPort}`}</span>
              <span className="min-w-0 truncate" title={st?.error ?? undefined}><Badge tone={st?.status === "active" ? "good" : st?.status === "waiting" ? "warn" : st?.status === "error" ? "bad" : "muted"}>{starting === t.id ? "Starting…" : st?.status === "active" ? "Active" : (st?.error ?? "Stopped")}</Badge></span>
              <span className="flex items-center gap-1">{on ? <Button size="sm" onClick={() => void api.stopTunnel(t.id)}><Square />Stop</Button> : <Button size="sm" disabled={starting !== null} onClick={() => void start(t)}><Play />Start</Button>}<Menu items={[{ label: "Edit", disabled: on, run: () => setEditing(t) }, { label: "Delete", danger: true, run: () => void remove(t) }]}><IconButton label={`More actions for ${t.name}`} size="iconSm"><Ellipsis /></IconButton></Menu></span>
            </div>
          );
        })}
      </div>
      {editing && <Editor initial={editing} onDone={(c) => { setEditing(null); if (c) load(); }} />}
    </div>
  );
}
