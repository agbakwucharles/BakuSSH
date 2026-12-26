import { Empty, SearchInput, Toolbar } from "@/components/common";
import { Button, IconButton } from "@/components/ui/button";
import { Checkbox, Input, Select } from "@/components/ui/form";
import { api, AppError } from "@/lib/ipc";
import type { Engine, LogLine, LogSource, Session } from "@/lib/types";
import { cn } from "@/lib/utils";
import { fail, toast, useApp } from "@/store/app";
import { useVirtualizer } from "@tanstack/react-virtual";
import { listen } from "@tauri-apps/api/event";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { ArrowDownToLine, Copy, Download, Pause, Play, ScrollText, Square } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";

const KEEP = 10_000;
type Row = LogLine & { n: number };
type Status = { state: "idle" | "starting" | "live" | "paused" } | { state: "ended"; message: string };
const TONE = { error: "text-bad", warning: "text-warn", info: "", debug: "text-muted" };
const RANK = { error: 3, warning: 2, info: 1, debug: 0 };

export function lineText(l: LogLine) {
  return [l.ts ? new Date(l.ts).toISOString() : "", l.source ?? "", l.text].filter(Boolean).join(" ");
}

export function Logs({ session }: { session: Session }) {
  const [type, setType] = useState<LogSource["type"]>("journal");
  const [value, setValue] = useState("");
  const [priority, setPriority] = useState("");
  const [engine, setEngine] = useState<Engine>("docker");
  const [sudo, setSudo] = useState(false);
  const [choices, setChoices] = useState<{ value: string; label: string }[]>([]);
  const [rows, setRows] = useState<Row[]>([]);
  const [status, setStatus] = useState<Status>({ state: "idle" });
  const [q, setQ] = useState("");
  const [level, setLevel] = useState("");
  const [follow, setFollow] = useState(true);
  const [picked, setPicked] = useState<Set<number>>(new Set());
  const stream = useRef<string | null>(null);
  /** Lines can arrive before `log_start` returns the stream's id. */
  const early = useRef<Map<string, LogLine[]>>(new Map());
  const counter = useRef(0);
  const run = useRef(0);
  const scroller = useRef<HTMLDivElement>(null);

  const add = useCallback((lines: LogLine[]) => {
    const fresh = lines.map((l) => ({ ...l, n: counter.current++ }));
    setRows((r) => [...r, ...fresh].slice(-KEEP));
  }, []);
  useEffect(() => {
    const stops = Promise.all([
      listen<{ id: string; lines: LogLine[] }>("log-lines", ({ payload: p }) => {
        if (p.id === stream.current) add(p.lines);
        else if (early.current.size < 5) early.current.set(p.id, [...(early.current.get(p.id) ?? []), ...p.lines].slice(-KEEP));
      }),
      listen<{ id: string; code: number | null; lost: boolean }>("log-end", ({ payload: p }) => {
        if (p.id !== stream.current) return;
        stream.current = null;
        setStatus({ state: "ended", message: p.lost ? "The connection was lost" : p.code ? `The log ended with exit code ${p.code}` : "The log ended" });
      }),
    ]);
    return () => {
      // eslint-disable-next-line react-hooks/exhaustive-deps -- a counter, not a DOM node: the newest value is wanted
      run.current++;
      if (stream.current) void api.stopLog(stream.current);
      stream.current = null;
      void stops.then((s) => s.forEach((f) => f()));
    };
  }, [add]);

  const start = useCallback(async (source: LogSource, elevate: boolean) => {
    const mine = ++run.current;
    if (stream.current) void api.stopLog(stream.current);
    stream.current = null;
    early.current.clear();
    setRows([]);
    setPicked(new Set());
    setStatus({ state: "starting" });
    try {
      const id = await api.startLog(session.id, source, 1000, elevate);
      if (mine !== run.current) return void api.stopLog(id);
      stream.current = id;
      add(early.current.get(id) ?? []);
      early.current.clear();
      setStatus({ state: "live" });
    } catch (e) {
      if (mine === run.current) setStatus({ state: "ended", message: AppError.from(e).message });
    }
  }, [session.id, add]);

  // Another view asked for a specific log.
  const request = useApp((s) => s.logRequest);
  useEffect(() => {
    if (!request) return;
    useApp.setState({ logRequest: null });
    setType(request.type);
    setValue(request.type === "journal" ? (request.unit ?? "") : request.type === "file" ? request.path : String(request.id));
    if (request.type === "container") setEngine(request.engine);
    void start(request, false);
  }, [request, start]);

  useEffect(() => {
    let live = true;
    const load = async () => {
      if (type === "journal") return (await api.services(session.id)).map((s) => ({ value: s.unit, label: s.unit.replace(/\.service$/, "") }));
      if (type === "container") return (await api.containers(session.id, engine, sudo)).map((c) => ({ value: c.name || c.id, label: c.name || c.id }));
      if (type === "pm2") return (await api.pm2(session.id)).map((a) => ({ value: String(a.id), label: a.name }));
      return [];
    };
    // The list is a convenience; if it cannot be read, starting the log explains why.
    load().then((c) => live && setChoices(c), () => live && setChoices([]));
    return () => { live = false; };
  }, [type, engine, sudo, session.id]);

  const source = (): LogSource | null => type === "journal" ? { type, unit: value || null, priority: priority ? Number(priority) : null } : type === "file" ? (value.startsWith("/") ? { type, path: value } : null) : type === "container" ? (value ? { type, engine, id: value } : null) : value ? { type, id: Number(value) } : null;
  const ready = source();
  const min = level ? RANK[level as keyof typeof RANK] : null;
  const shown = rows.filter((r) => (min === null || (r.level !== null && RANK[r.level] >= min)) && (!q || lineText(r).toLowerCase().includes(q.toLowerCase())));
  const virtual = useVirtualizer({ count: shown.length, getScrollElement: () => scroller.current, estimateSize: () => 18, overscan: 30, getItemKey: (i) => shown[i]?.n ?? i });
  useEffect(() => { if (follow && shown.length) virtual.scrollToIndex(shown.length - 1, { align: "end" }); }, [follow, shown.length, rows, virtual]);
  const pause = async () => {
    if (!stream.current) return;
    const paused = status.state !== "paused";
    try { await api.pauseLog(stream.current, paused); setStatus({ state: paused ? "paused" : "live" }); } catch (e) { fail(e); }
  };
  const chosen = picked.size ? shown.filter((r) => picked.has(r.n)) : shown;
  const copy = () => void writeText(chosen.map(lineText).join("\n")).then(() => toast("success", `Copied ${chosen.length} lines`), fail);
  const save = () => void api.saveLog(`${session.name}-${type}.log`, chosen.map(lineText).join("\n") + "\n").then((ok) => { if (ok) toast("success", `Saved ${chosen.length} lines`); }, fail);
  const active = status.state === "live" || status.state === "paused";
  return (
    <div className="flex h-full flex-col">
      <Toolbar>
        <Select aria-label="Log source" value={type} onChange={(e) => { setType(e.target.value as LogSource["type"]); setValue(""); }}><option value="journal">System journal</option><option value="file">Log file</option><option value="container">Container</option><option value="pm2">PM2</option></Select>
        {type === "container" && <Select aria-label="Container engine" value={engine} onChange={(e) => { setEngine(e.target.value as Engine); setValue(""); }}><option value="docker">Docker</option><option value="podman">Podman</option></Select>}
        {type === "file" ? <Input aria-label="Log file path" className="w-72 font-mono text-xs" placeholder="/var/log/nginx/error.log" value={value} onChange={(e) => setValue(e.target.value)} onKeyDown={(e) => { if (e.key === "Enter" && ready) void start(ready, sudo); }} />
          : <Select aria-label="Item" className="w-56" value={value} onChange={(e) => setValue(e.target.value)}><option value="">{type === "journal" ? "All services" : "Choose one"}</option>{value && !choices.some((c) => c.value === value) && <option value={value}>{value}</option>}{choices.map((c) => <option key={c.value} value={c.value}>{c.label}</option>)}</Select>}
        {type === "journal" && <Select aria-label="Minimum severity" value={priority} onChange={(e) => setPriority(e.target.value)}><option value="">Any severity</option><option value="3">Errors</option><option value="4">Warnings and up</option><option value="6">Info and up</option></Select>}
        <Checkbox checked={sudo} onChange={setSudo}>Use sudo</Checkbox>
        <Button variant="primary" disabled={!ready || status.state === "starting"} onClick={() => ready && void start(ready, sudo)}><Play />{active ? "Restart" : "Start"}</Button>
        <IconButton label={status.state === "paused" ? "Resume" : "Pause"} disabled={!active} onClick={() => void pause()}>{status.state === "paused" ? <Play /> : <Pause />}</IconButton>
        <IconButton label="Stop" disabled={!active} onClick={() => stream.current && void api.stopLog(stream.current)}><Square /></IconButton>
      </Toolbar>
      <div className="flex h-9 shrink-0 items-center gap-2 border-b px-3">
        <SearchInput value={q} onChange={setQ} placeholder="Filter lines" />
        <Select aria-label="Show severity" value={level} onChange={(e) => setLevel(e.target.value)} title="Uses the journal's severity, or words like ERROR in other logs"><option value="">All lines</option><option value="error">Errors</option><option value="warning">Warnings and up</option><option value="info">Info and up</option></Select>
        <span className="truncate text-xs text-muted" role="status">{shown.length} of {rows.length} lines{rows.length >= KEEP && " (older lines dropped)"}{picked.size > 0 && `, ${picked.size} selected`} · {{ idle: "Not started", starting: "Starting…", live: "Live", paused: "Paused", ended: "" }[status.state]}{status.state === "ended" && status.message}</span>
        <span className="ml-auto" />
        <IconButton label="Follow new lines" aria-pressed={follow} className={cn(follow && "text-accent-text")} onClick={() => setFollow(!follow)}><ArrowDownToLine /></IconButton>
        <IconButton label={picked.size ? "Copy selected lines" : "Copy shown lines"} disabled={!shown.length} onClick={copy}><Copy /></IconButton>
        <IconButton label={picked.size ? "Save selected lines" : "Save shown lines"} disabled={!shown.length} onClick={save}><Download /></IconButton>
      </div>
      <div ref={scroller} role="log" aria-label="Log lines" className="min-h-0 flex-1 overflow-auto font-mono text-xs leading-[18px]" onWheel={(e) => { if (e.deltaY < 0) setFollow(false); }}>
        {!shown.length ? <Empty icon={ScrollText} title={rows.length ? "No line matches" : active ? "Waiting for log lines…" : status.state === "ended" ? status.message : "Choose a log and press Start"} /> : (
          <div style={{ height: virtual.getTotalSize(), position: "relative" }}>
            {virtual.getVirtualItems().map((v) => {
              const r = shown[v.index];
              return r && (
                <div key={v.key} data-index={v.index} ref={virtual.measureElement} style={{ position: "absolute", top: 0, left: 0, right: 0, transform: `translateY(${v.start}px)` }} onClick={() => setPicked((s) => { const n = new Set(s); if (!n.delete(r.n)) n.add(r.n); return n; })}
                  className={cn("flex gap-3 px-3 hover:bg-raised/50", picked.has(r.n) && "bg-raised")}>
                  {r.ts && <span className="shrink-0 text-muted">{new Date(r.ts).toLocaleTimeString()}</span>}{r.source && <span className="w-28 shrink-0 truncate text-muted">{r.source}</span>}<span className={cn("min-w-0 whitespace-pre-wrap break-all", r.level && TONE[r.level])}>{r.text}</span>
                </div>
              );
            })}
          </div>
        )}
      </div>
    </div>
  );
}
