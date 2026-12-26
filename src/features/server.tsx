import { Chart, CPU, health, HealthBadge, MEMORY, Meter, NETWORK } from "@/components/charts";
import { Badge, Empty, ErrorState, SearchInput, Spinner, StateDot, stateLabel, Table, Tabs, Toolbar, useLoad, type Column } from "@/components/common";
import { Button, IconButton } from "@/components/ui/button";
import { Dialog } from "@/components/ui/dialog";
import { Checkbox, Select } from "@/components/ui/form";
import { Menu, type MenuItem } from "@/components/ui/menu";
import { api, AppError } from "@/lib/ipc";
import type { Container, Engine, Pm2App, Process, Sample, Service, Session } from "@/lib/types";
import { bytes, clock, duration, percent, ratio } from "@/lib/utils";
import { closeSession, confirm, fail, isConnected, toast, useApp, withPrivilege, type ServerTab } from "@/store/app";
import { useMonitor } from "@/store/monitor";
import { Boxes, Ellipsis, Pause, Play, Plug, RefreshCw, RotateCw, Server, Square, Table2, Unplug } from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import { Files } from "./files";
import { Logs } from "./logs";
import { Terminals } from "./terminals";

const TABS: { id: ServerTab; label: string }[] = [
  { id: "overview", label: "Overview" }, { id: "terminal", label: "Terminal" }, { id: "files", label: "Files" }, { id: "processes", label: "Processes" },
  { id: "services", label: "Services" }, { id: "containers", label: "Containers" }, { id: "pm2", label: "PM2" }, { id: "logs", label: "Logs" },
];

const Fact = ({ label, value }: { label: string; value: string | null | undefined }) => (
  <div className="min-w-0"><dt className="text-xs text-muted">{label}</dt><dd className="selectable truncate" title={value ?? undefined}>{value ?? "Unavailable"}</dd></div>
);

function Overview({ session }: { session: Session }) {
  const settings = useApp((s) => s.settings);
  const { samples: live, error } = useMonitor(session.id);
  const [range, setRange] = useState(0);
  const [stored, setStored] = useState<Sample[]>([]);
  const [table, setTable] = useState(false);
  useEffect(() => { if (range) void api.storedMetrics(session.id, range).then(setStored, fail); }, [range, session.id]);
  const s = live.at(-1);
  const samples = range ? stored : live;
  if (!settings) return null;
  if (!s) return error ? <ErrorState error={new AppError("remote", error)} /> : <Spinner label="Reading system information…" />;
  const swap = s.swap && s.swap.total === 0 ? "No swap configured" : s.swap ? `${bytes(s.swap.used)} of ${bytes(s.swap.total)}` : undefined;
  return (
    <div className="h-full space-y-3 overflow-auto p-3">
      <dl className="grid grid-cols-4 gap-x-6 gap-y-3 rounded-md border bg-panel p-3 xl:grid-cols-8">
        <Fact label="Hostname" value={s.hostname} /><Fact label="System" value={s.os} /><Fact label="Kernel" value={s.kernel} /><Fact label="Architecture" value={s.arch} />
        <Fact label="Uptime" value={s.uptime === null ? null : duration(s.uptime)} /><Fact label="Load (1, 5, 15 min)" value={s.load?.map((x) => x.toFixed(2)).join("  ")} /><Fact label="Processes" value={s.processes?.toString()} /><Fact label="CPU temperature" value={s.temperature === null ? null : `${s.temperature.toFixed(0)} °C`} />
      </dl>
      <div className="grid grid-cols-3 gap-6 rounded-md border bg-panel p-3">
        <Meter label="CPU" value={s.cpu} limit={settings.alertCpu} detail={s.cores ? `${s.cores} cores` : undefined} />
        <Meter label="Memory" value={ratio(s.memory)} limit={settings.alertMemory} detail={s.memory ? `${bytes(s.memory.used)} of ${bytes(s.memory.total)}` : undefined} />
        {s.swap?.total === 0 ? <div><p className="text-xs text-muted">Swap</p><p className="mt-1">{swap}</p></div> : <Meter label="Swap" value={ratio(s.swap)} limit={90} detail={swap} />}
      </div>
      <div className="flex items-center gap-3">
        <HealthBadge value={health(s, settings)} />
        {error && <span className="truncate text-xs text-warn">{error}</span>}
        <span className="ml-auto" />
        {settings.monitorStore && session.saved && <Select aria-label="Time range" value={range} onChange={(e) => setRange(Number(e.target.value))}><option value={0}>This session</option><option value={1}>Last hour</option><option value={24}>Last 24 hours</option><option value={168}>Last 7 days</option></Select>}
        <Button size="sm" aria-pressed={table} onClick={() => setTable(!table)}><Table2 />{table ? "Show charts" : "Show table"}</Button>
      </div>
      {table ? (
        <div className="h-72 rounded-md border"><Table label="Readings" rows={[...samples].reverse()} rowKey={(x) => String(x.ts)} columns={[
          { id: "ts", label: "Time", width: "7rem", cell: (x) => clock(x.ts) }, { id: "cpu", label: "CPU", width: "1fr", align: "right", cell: (x) => percent(x.cpu, 1) }, { id: "mem", label: "Memory", width: "1fr", align: "right", cell: (x) => percent(ratio(x.memory), 1) },
          { id: "rx", label: "Received/s", width: "1fr", align: "right", cell: (x) => bytes(x.netRx) }, { id: "tx", label: "Sent/s", width: "1fr", align: "right", cell: (x) => bytes(x.netTx) }, { id: "load", label: "Load", width: "1fr", align: "right", cell: (x) => x.load?.[0].toFixed(2) ?? "–" },
        ]} /></div>
      ) : (
        <div className="grid grid-cols-1 gap-3 xl:grid-cols-3">
          <Chart title="CPU" samples={samples} lines={[CPU]} unit="percent" /><Chart title="Memory" samples={samples} lines={[MEMORY]} unit="percent" /><Chart title="Network" samples={samples} lines={NETWORK} unit="bytes" />
        </div>
      )}
      <section className="rounded-md border bg-panel p-3">
        <h2 className="mb-2 font-medium">Filesystems</h2>
        {s.disks?.length ? <div className="grid grid-cols-2 gap-x-8 gap-y-3 xl:grid-cols-3">{s.disks.map((d) => <Meter key={d.mount} label={d.mount} value={ratio({ total: d.used + d.available, used: d.used })} limit={settings.alertDisk} detail={`${bytes(d.available)} free of ${bytes(d.total)} · ${d.filesystem}${d.fsType ? ` (${d.fsType})` : ""}`} />)}</div> : <p className="text-muted">Unavailable</p>}
      </section>
    </div>
  );
}

const SIGNALS = [["TERM", "Ask to quit (TERM)"], ["INT", "Interrupt (INT)"], ["HUP", "Hang up (HUP)"], ["STOP", "Pause (STOP)"], ["CONT", "Resume (CONT)"], ["KILL", "Force quit (KILL)"]] as const;
const PROC: Record<string, string> = { R: "Running", S: "Sleeping", D: "Waiting for disk", Z: "Zombie", T: "Stopped", t: "Traced", I: "Idle", U: "Waiting" };

function Processes({ session }: { session: Session }) {
  const { data, error, loading, reload } = useLoad(useCallback(() => api.processes(session.id), [session.id]), 5000);
  const [q, setQ] = useState("");
  const [open, setOpen] = useState<Process | null>(null);
  if (error && !data) return <ErrorState error={error} retry={() => void reload()} />;
  if (!data) return <Spinner />;
  const rows = data.filter((p) => `${p.pid} ${p.user} ${p.command}`.toLowerCase().includes(q.toLowerCase()));
  const signal = async (p: Process, sig: string) => {
    if (!(await confirm({ title: `Send ${sig} to process ${p.pid}?`, body: `${p.command}\n\nOwner: ${p.user}${sig === "KILL" ? "\nThe process cannot save its work." : ""}`, confirm: `Send ${sig}`, danger: true }))) return;
    try {
      await withPrivilege(`Sending ${sig} to ${p.pid}`, (e) => api.signal(session.id, p.pid, sig, e));
      setOpen(null);
      await reload();
    } catch (e) { fail(e); }
  };
  const menu = (p: Process): MenuItem[] => [{ label: "Details", run: () => setOpen(p) }, "-", ...SIGNALS.map(([s, label]) => ({ label, danger: s === "KILL", disabled: p.pid <= 1, run: () => void signal(p, s) }))];
  const columns: Column<Process>[] = [
    { id: "pid", label: "PID", width: "4.5rem", align: "right", cell: (p) => p.pid, sort: (p) => p.pid },
    { id: "command", label: "Command", width: "minmax(0,1fr)", cell: (p) => <span className="font-mono text-xs" title={p.command}>{p.command}</span>, sort: (p) => p.command },
    { id: "user", label: "Owner", width: "7rem", cell: (p) => p.user, sort: (p) => p.user },
    { id: "state", label: "Status", width: "7rem", cell: (p) => PROC[p.state[0] ?? ""] ?? p.state, sort: (p) => p.state },
    { id: "cpu", label: "CPU", width: "4rem", align: "right", cell: (p) => percent(p.cpu, 1), sort: (p) => p.cpu },
    { id: "memory", label: "Memory", width: "4.5rem", align: "right", cell: (p) => percent(p.memory, 1), sort: (p) => p.memory },
    { id: "rss", label: "Resident", width: "5rem", align: "right", cell: (p) => bytes(p.rss), sort: (p) => p.rss },
    { id: "menu", label: "", width: "1.5rem", cell: (p) => <Menu items={menu(p)}><IconButton label={`Actions for process ${p.pid}`} size="iconSm"><Ellipsis /></IconButton></Menu> },
  ];
  return (
    <div className="flex h-full flex-col">
      <Toolbar><SearchInput value={q} onChange={setQ} placeholder="Filter processes" /><span className="text-xs text-muted">{rows.length} of {data.length}</span>{error && <span className="truncate text-xs text-warn">{error.message}</span>}<IconButton className="ml-auto" label="Refresh" onClick={() => void reload()}><RefreshCw className={loading ? "animate-spin" : ""} /></IconButton></Toolbar>
      <div className="min-h-0 flex-1"><Table label="Processes" rows={rows} columns={columns} rowKey={(p) => String(p.pid)} initialSort={{ id: "cpu", desc: true }} onOpen={setOpen} /></div>
      {open && (
        <Dialog title={`Process ${open.pid}`} onClose={() => setOpen(null)} footer={<><Button onClick={() => setOpen(null)}>Close</Button><Button variant="danger" disabled={open.pid <= 1} onClick={() => void signal(open, "TERM")}>Ask to quit</Button></>}>
          <dl className="grid grid-cols-3 gap-3"><Fact label="Owner" value={open.user} /><Fact label="Parent" value={String(open.ppid)} /><Fact label="Running for" value={open.elapsed} /><Fact label="CPU" value={percent(open.cpu, 1)} /><Fact label="Memory" value={percent(open.memory, 1)} /><Fact label="Resident" value={bytes(open.rss)} /></dl>
          <pre className="selectable mt-3 max-h-48 overflow-auto whitespace-pre-wrap break-all rounded-md border bg-bg p-2 font-mono text-xs">{open.command}</pre>
        </Dialog>
      )}
    </div>
  );
}

const tone = (a: string) => (["active", "running", "online"].includes(a) ? "good" : ["failed", "errored", "dead"].includes(a) ? "bad" : ["activating", "deactivating", "reloading", "restarting", "launching", "stopping", "paused"].includes(a) ? "warn" : "muted") as "good" | "bad" | "warn" | "muted";
const viewLogs = (r: ReturnType<typeof useApp.getState>["logRequest"]) => useApp.setState({ logRequest: r, serverTab: "logs" });

function Services({ session }: { session: Session }) {
  const { data, error, loading, reload } = useLoad(useCallback(() => api.services(session.id), [session.id]));
  const [q, setQ] = useState("");
  const [state, setState] = useState("all");
  const [open, setOpen] = useState<Service | null>(null);
  const [details, setDetails] = useState<Record<string, string> | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  useEffect(() => {
    if (!open) return;
    let live = true;
    api.serviceDetails(session.id, open.unit).then((d) => live && setDetails(d), fail);
    return () => { live = false; setDetails(null); };
  }, [open, session.id]);
  if (error && !data) return <ErrorState error={error} retry={() => void reload()} />;
  if (!data) return <Spinner />;
  const act = async (s: Service, action: string) => {
    if (["stop", "restart", "disable"].includes(action) && !(await confirm({ title: `${action[0]?.toUpperCase()}${action.slice(1)} ${s.unit}?`, body: s.description || undefined, confirm: `${action[0]?.toUpperCase()}${action.slice(1)}`, danger: action !== "restart" }))) return;
    setBusy(s.unit);
    try {
      await withPrivilege(`${action} ${s.unit}`, (e) => api.serviceAction(session.id, s.unit, action, e));
      toast("success", `${s.unit}: ${action} succeeded`);
    } catch (e) { fail(e); } finally { setBusy(null); await reload(); }
  };
  const menu = (s: Service): MenuItem[] => [
    { label: "Start", disabled: s.active === "active", run: () => void act(s, "start") }, { label: "Stop", disabled: s.active !== "active", run: () => void act(s, "stop") }, { label: "Restart", run: () => void act(s, "restart") }, "-",
    { label: "Enable at boot", disabled: s.enabled !== "disabled", run: () => void act(s, "enable") }, { label: "Disable at boot", disabled: s.enabled !== "enabled", run: () => void act(s, "disable") }, "-",
    { label: "Details", run: () => setOpen(s) }, { label: "View logs", run: () => viewLogs({ type: "journal", unit: s.unit, priority: null }) },
  ];
  const rows = data.filter((s) => `${s.unit} ${s.description}`.toLowerCase().includes(q.toLowerCase()) && (state === "all" || (state === "enabled" ? s.enabled === "enabled" : s.active === state)));
  const columns: Column<Service>[] = [
    { id: "unit", label: "Service", width: "minmax(0,1fr)", cell: (s) => <span title={s.unit}>{s.unit.replace(/\.service$/, "")}</span>, sort: (s) => s.unit },
    { id: "active", label: "State", width: "9rem", cell: (s) => busy === s.unit ? "Working…" : <Badge tone={tone(s.active)}>{s.active} ({s.sub})</Badge>, sort: (s) => s.active },
    { id: "enabled", label: "At boot", width: "6rem", cell: (s) => <span className="text-muted">{s.enabled ?? "–"}</span>, sort: (s) => s.enabled },
    { id: "description", label: "Description", width: "minmax(0,1.2fr)", cell: (s) => <span className="text-muted" title={s.description}>{s.description}</span> },
    { id: "menu", label: "", width: "1.5rem", cell: (s) => <Menu items={menu(s)}><IconButton label={`Actions for ${s.unit}`} size="iconSm"><Ellipsis /></IconButton></Menu> },
  ];
  return (
    <div className="flex h-full flex-col">
      <Toolbar><SearchInput value={q} onChange={setQ} placeholder="Filter services" /><Select aria-label="State" value={state} onChange={(e) => setState(e.target.value)}><option value="all">All states</option><option value="active">Active</option><option value="inactive">Inactive</option><option value="failed">Failed</option><option value="enabled">Enabled at boot</option></Select><span className="text-xs text-muted">{rows.length} of {data.length}</span><IconButton className="ml-auto" label="Refresh" onClick={() => void reload()}><RefreshCw className={loading ? "animate-spin" : ""} /></IconButton></Toolbar>
      <div className="min-h-0 flex-1"><Table label="Services" rows={rows} columns={columns} rowKey={(s) => s.unit} initialSort={{ id: "unit", desc: false }} onOpen={setOpen} /></div>
      {open && <Dialog title={open.unit} onClose={() => setOpen(null)} width="max-w-2xl">{details ? <dl className="selectable grid grid-cols-[11rem_1fr] gap-x-3 gap-y-1">{Object.entries(details).map(([k, v]) => <div key={k} className="contents"><dt className="text-muted">{k}</dt><dd className="break-words">{k === "MemoryCurrent" ? bytes(Number(v)) : v}</dd></div>)}</dl> : <Spinner />}</Dialog>}
    </div>
  );
}

type Kind = "containers" | "compose" | "stats" | "images" | "volumes" | "networks";
function Containers({ session }: { session: Session }) {
  const [sudo, setSudo] = useState(false);
  const engines = useLoad(useCallback(() => api.engines(session.id, sudo), [session.id, sudo]));
  const [chosen, setEngine] = useState<Engine | null>(null);
  const [kind, setKind] = useState<Kind>("containers");
  if (engines.error) return <ErrorState error={engines.error} retry={() => void engines.reload()} />;
  if (!engines.data) return <Spinner label="Looking for Docker and Podman…" />;
  const first = engines.data.find((e) => !e.error) ?? engines.data[0];
  const engine = engines.data.find((e) => e.engine === chosen) ?? first;
  if (!engine) return <Empty icon={Boxes} title="No container engine">Neither Docker nor Podman is installed for this user.</Empty>;
  return (
    <div className="flex h-full flex-col">
      <Toolbar>
        {engines.data.length > 1 ? <Select aria-label="Container engine" value={engine.engine} onChange={(e) => setEngine(e.target.value as Engine)}>{engines.data.map((e) => <option key={e.engine} value={e.engine}>{e.engine === "docker" ? "Docker" : "Podman"}</option>)}</Select> : <span className="font-medium">{engine.engine === "docker" ? "Docker" : "Podman"}</span>}
        <span className="text-xs text-muted">{engine.version}</span>
        <Tabs label="Container resources" value={kind} onChange={setKind} tabs={[{ id: "containers", label: "Containers" }, { id: "compose", label: "Compose" }, { id: "stats", label: "Usage" }, { id: "images", label: "Images" }, { id: "volumes", label: "Volumes" }, { id: "networks", label: "Networks" }]} />
        <span className="ml-auto"><Checkbox checked={sudo} onChange={setSudo}>Use sudo</Checkbox></span>
      </Toolbar>
      <div className="min-h-0 flex-1">
        {engine.error ? <Empty icon={Boxes} title="The engine cannot be used" action={!sudo && <Button onClick={() => setSudo(true)}>Use sudo</Button>}>{engine.error}</Empty>
          : kind === "containers" || kind === "compose" ? <ContainerList key={engine.engine + String(sudo)} session={session} engine={engine.engine} sudo={sudo} grouped={kind === "compose"} />
          : <Resources key={engine.engine + kind + String(sudo)} session={session} engine={engine.engine} kind={kind} sudo={sudo} />}
      </div>
    </div>
  );
}

function ContainerList({ session, engine, sudo, grouped }: { session: Session; engine: Engine; sudo: boolean; grouped: boolean }) {
  const { data, error, loading, reload } = useLoad(useCallback(() => api.containers(session.id, engine, sudo), [session.id, engine, sudo]), sudo ? 0 : 10_000);
  const [q, setQ] = useState("");
  const [all, setAll] = useState(true);
  const [inspect, setInspect] = useState<{ name: string; value: unknown } | null>(null);
  if (error && !data) return <ErrorState error={error} retry={() => void reload()} />;
  if (!data) return <Spinner />;
  const act = async (c: Container, action: string) => {
    if (action !== "start" && !(await confirm({ title: `${action[0]?.toUpperCase()}${action.slice(1)} ${c.name}?`, body: action === "remove" ? "The container and any data stored inside it are deleted. Volumes are kept." : `Image: ${c.image}`, confirm: `${action[0]?.toUpperCase()}${action.slice(1)}`, danger: action === "remove" }))) return;
    try {
      await withPrivilege(`${action} ${c.name}`, (e) => api.containerAction(session.id, engine, c.id, action, e || sudo));
    } catch (e) { fail(e); }
    await reload();
  };
  const menu = (c: Container): MenuItem[] => {
    const up = c.state === "running";
    return [{ label: "Start", disabled: up, run: () => void act(c, "start") }, { label: "Stop", disabled: !up, run: () => void act(c, "stop") }, { label: "Restart", run: () => void act(c, "restart") }, "-",
      { label: "View logs", run: () => viewLogs({ type: "container", engine, id: c.name || c.id }) }, { label: "Inspect", run: () => void api.inspectContainer(session.id, engine, c.id, sudo).then((value) => setInspect({ name: c.name, value }), fail) }, "-",
      { label: "Remove", danger: true, disabled: up, hint: up ? "stop it first" : undefined, run: () => void act(c, "remove") }];
  };
  const rows = data.filter((c) => (all || c.state === "running") && (!grouped || c.project) && `${c.name} ${c.image} ${c.project ?? ""}`.toLowerCase().includes(q.toLowerCase()));
  const columns: Column<Container>[] = [
    ...(grouped ? [{ id: "project", label: "Project", width: "minmax(0,.7fr)", cell: (c: Container) => <span title={c.composeFile ?? undefined}>{c.project}{c.service && <span className="text-muted"> / {c.service}</span>}</span>, sort: (c: Container) => `${c.project} ${c.service}` }] : []),
    { id: "name", label: "Name", width: "minmax(0,1fr)", cell: (c) => c.name, sort: (c) => c.name },
    { id: "state", label: "State", width: "minmax(0,.9fr)", cell: (c) => <Badge tone={tone(c.state)}>{c.status || c.state}</Badge>, sort: (c) => c.state },
    { id: "image", label: "Image", width: "minmax(0,1.1fr)", cell: (c) => <span className="text-muted" title={c.image}>{c.image}</span>, sort: (c) => c.image },
    { id: "ports", label: "Ports", width: "minmax(0,1fr)", cell: (c) => <span className="font-mono text-xs text-muted" title={c.ports}>{c.ports}</span> },
    { id: "menu", label: "", width: "1.5rem", cell: (c) => <Menu items={menu(c)}><IconButton label={`Actions for ${c.name}`} size="iconSm"><Ellipsis /></IconButton></Menu> },
  ];
  return (
    <div className="flex h-full flex-col">
      <Toolbar><SearchInput value={q} onChange={setQ} placeholder="Filter containers" /><Checkbox checked={all} onChange={setAll}>Show stopped</Checkbox><span className="text-xs text-muted">{rows.length} shown</span><IconButton className="ml-auto" label="Refresh" onClick={() => void reload()}><RefreshCw className={loading ? "animate-spin" : ""} /></IconButton></Toolbar>
      <div className="min-h-0 flex-1">{rows.length ? <Table label="Containers" rows={rows} columns={columns} rowKey={(c) => c.id} initialSort={{ id: grouped ? "project" : "name", desc: false }} /> : <Empty icon={Boxes} title={grouped ? "No Compose projects" : "No containers"} />}</div>
      {inspect && <Dialog title={inspect.name} width="max-w-4xl" onClose={() => setInspect(null)}><p className="mb-2 text-xs text-muted">Values of environment variables are hidden because they often contain passwords.</p><pre className="selectable overflow-auto rounded-md border bg-bg p-2 font-mono text-xs">{JSON.stringify(inspect.value, null, 2)}</pre></Dialog>}
    </div>
  );
}

const RESOURCE: Record<Exclude<Kind, "containers" | "compose">, [string, string][]> = {
  stats: [["name", "Name"], ["cpu", "CPU"], ["memory", "Memory"], ["memoryPercent", "Memory %"], ["net", "Network"], ["block", "Disk"], ["pids", "Processes"]],
  images: [["name", "Image"], ["id", "ID"], ["size", "Size"], ["created", "Created"]], volumes: [["name", "Name"], ["driver", "Driver"], ["mount", "Location"]], networks: [["name", "Name"], ["driver", "Driver"], ["scope", "Scope"], ["id", "ID"]],
};
function Resources({ session, engine, kind, sudo }: { session: Session; engine: Engine; kind: keyof typeof RESOURCE; sudo: boolean }) {
  const { data, error, reload } = useLoad(useCallback(() => api.containerResources(session.id, engine, kind, sudo), [session.id, engine, kind, sudo]), kind === "stats" && !sudo ? 5000 : 0);
  if (error && !data) return <ErrorState error={error} retry={() => void reload()} />;
  if (!data) return <Spinner />;
  if (!data.length) return <Empty icon={Boxes} title={kind === "stats" ? "No running containers" : `No ${kind}`} />;
  const show = (k: string, v: string) => (k === "size" && /^\d+$/.test(v) ? bytes(Number(v)) : k === "id" ? v.replace(/^sha256:/, "").slice(0, 12) : k === "created" && /^\d{9,}$/.test(v) ? new Date(Number(v) * 1000).toLocaleDateString() : v || "–");
  return <Table<Record<string, string>> label={kind} rows={data} rowKey={(r) => `${r["id"] ?? ""}${r["name"] ?? ""}`} columns={RESOURCE[kind].map(([id, label], i) => ({ id, label, width: i === 0 ? "minmax(0,1.5fr)" : "minmax(0,1fr)", cell: (r) => <span title={r[id]}>{show(id, r[id] ?? "")}</span>, sort: (r) => r[id] ?? null }))} />;
}

function Pm2({ session }: { session: Session }) {
  const { data, error, loading, reload } = useLoad(useCallback(() => api.pm2(session.id), [session.id]), 5000);
  if (error && !data) return <ErrorState error={error} retry={() => void reload()} />;
  if (!data) return <Spinner label="Looking for PM2…" />;
  const act = async (a: Pm2App, action: string) => {
    if (action !== "start" && !(await confirm({ title: `${action[0]?.toUpperCase()}${action.slice(1)} ${a.name}?`, body: a.script ?? undefined, confirm: `${action[0]?.toUpperCase()}${action.slice(1)}` }))) return;
    await api.pm2Action(session.id, a.id, action).catch(fail);
    await reload();
  };
  const columns: Column<Pm2App>[] = [
    { id: "id", label: "ID", width: "2.5rem", align: "right", cell: (a) => a.id, sort: (a) => a.id }, { id: "name", label: "Application", width: "minmax(0,1fr)", cell: (a) => <span title={a.script ?? undefined}>{a.name}{a.version && <span className="ml-2 text-xs text-muted">{a.version}</span>}</span>, sort: (a) => a.name },
    { id: "status", label: "Status", width: "7rem", cell: (a) => <Badge tone={tone(a.status)}>{a.status}</Badge>, sort: (a) => a.status }, { id: "mode", label: "Mode", width: "4.5rem", cell: (a) => a.mode }, { id: "pid", label: "PID", width: "5rem", align: "right", cell: (a) => a.pid ?? "–", sort: (a) => a.pid },
    { id: "cpu", label: "CPU", width: "4rem", align: "right", cell: (a) => percent(a.cpu, 1), sort: (a) => a.cpu }, { id: "memory", label: "Memory", width: "5rem", align: "right", cell: (a) => bytes(a.memory), sort: (a) => a.memory },
    { id: "uptime", label: "Uptime", width: "6rem", align: "right", cell: (a) => (a.startedAt === null ? "–" : duration((Date.now() - a.startedAt) / 1000)), sort: (a) => (a.startedAt === null ? null : -a.startedAt) }, { id: "restarts", label: "Restarts", width: "4.5rem", align: "right", cell: (a) => a.restarts ?? "–", sort: (a) => a.restarts },
    { id: "actions", label: "", width: "9rem", cell: (a) => (
      <span className="flex justify-end">{a.status === "online" ? <IconButton label={`Stop ${a.name}`} size="iconSm" onClick={() => void act(a, "stop")}><Square /></IconButton> : <IconButton label={`Start ${a.name}`} size="iconSm" onClick={() => void act(a, "start")}><Play /></IconButton>}<IconButton label={`Restart ${a.name}`} size="iconSm" onClick={() => void act(a, "restart")}><RotateCw /></IconButton><Menu items={[{ label: "Reload without downtime", disabled: a.mode !== "cluster", hint: a.mode === "cluster" ? undefined : "cluster only", run: () => void act(a, "reload") }, { label: "View logs", run: () => viewLogs({ type: "pm2", id: a.id }) }]}><IconButton label={`More actions for ${a.name}`} size="iconSm"><Ellipsis /></IconButton></Menu></span>) },
  ];
  return (
    <div className="flex h-full flex-col">
      <Toolbar><span>{data.length} application{data.length === 1 ? "" : "s"}</span><IconButton className="ml-auto" label="Refresh" onClick={() => void reload()}><RefreshCw className={loading ? "animate-spin" : ""} /></IconButton></Toolbar>
      <div className="min-h-0 flex-1">{data.length ? <Table label="PM2 applications" rows={data} columns={columns} rowKey={(a) => String(a.id)} /> : <Empty icon={Pause} title="PM2 has no applications" />}</div>
    </div>
  );
}

function Offline({ session }: { session: Session }) {
  const st = session.state;
  const waiting = st.status === "connecting" || st.status === "reconnecting";
  return (
    <Empty icon={waiting ? Plug : Unplug} title={waiting ? `${stateLabel(session)} to ${session.host}…` : st.status === "failed" ? "The connection failed" : "Disconnected"} action={waiting ? <Button onClick={() => void api.disconnect(session.id)}>Cancel</Button> : <><Button variant="primary" onClick={() => void api.reconnect(session.id).catch(fail)}>Connect again</Button><Button onClick={() => void closeSession(session.id)}>Close</Button></>}>
      <span className="selectable whitespace-pre-wrap">{st.status === "failed" ? st.error.message : st.status === "reconnecting" ? `Attempt ${st.attempt}. ${st.error}` : null}</span>
    </Empty>
  );
}

export function ServerWorkspace() {
  const { serverId, sessions, serverTab: tab, set } = useApp();
  const session = serverId ? sessions[serverId] : undefined;
  if (!session) return <Empty icon={Server} title="No server selected" action={<Button onClick={() => set({ view: "connections" })}>Go to connections</Button>} />;
  const up = isConnected(session);
  const id = session.id;
  return (
    <div className="flex h-full flex-col">
      <Toolbar className="pr-2">
        <StateDot session={session} /><span className="max-w-48 truncate font-semibold">{session.name}</span>
        <Tabs label="Server tools" value={tab} onChange={(t) => set({ serverTab: t })} tabs={TABS} />
        <span className="ml-auto" />
        {up && <Button size="sm" onClick={() => void confirm({ title: `Disconnect from ${session.name}?`, body: "Its terminals, tunnels and transfers stop.", confirm: "Disconnect" }).then((ok) => { if (ok) void api.disconnect(id); })}><Unplug />Disconnect</Button>}
      </Toolbar>
      <div className="min-h-0 flex-1" key={id}>
        {/* Terminals stay visible after a drop, so their output can still be read. */}
        {tab === "terminal" ? <Terminals server={id} /> : !up ? <Offline session={session} /> : tab === "overview" ? <Overview session={session} /> : tab === "files" ? <Files id={`files-${id}`} server={id} /> : tab === "processes" ? <Processes session={session} />
          : tab === "services" ? <Services session={session} /> : tab === "containers" ? <Containers session={session} /> : tab === "pm2" ? <Pm2 session={session} /> : <Logs session={session} />}
      </div>
    </div>
  );
}
