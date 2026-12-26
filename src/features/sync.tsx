import { Empty, Table, type Column } from "@/components/common";
import { Button } from "@/components/ui/button";
import { Checkbox, Field, Input, Select, Textarea } from "@/components/ui/form";
import { api } from "@/lib/ipc";
import type { Resolution, SyncItem, SyncPlan, SyncProfile, SyncReport } from "@/lib/types";
import { bytes, cn, duration, omit } from "@/lib/utils";
import { confirm, fail, isConnected, toast, useApp } from "@/store/app";
import { listen } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";
import { FolderSync } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";

const DEFAULT_EXCLUDE = ["node_modules", ".git", ".next", "dist", "build", ".env"];
const ACTIONS: Record<SyncItem["action"], { label: string; tone: string }> = {
  upload: { label: "Upload", tone: "" }, download: { label: "Download", tone: "" }, delete_local: { label: "Delete here", tone: "text-bad" },
  delete_remote: { label: "Delete on server", tone: "text-bad" }, conflict: { label: "Conflict", tone: "text-warn" }, blocked: { label: "Blocked", tone: "text-warn" },
};
const blank = (): SyncProfile => ({ id: "", name: "", connectionId: "", localPath: "", remotePath: "", options: { direction: "upload", checksum: false, delete: false, exclude: DEFAULT_EXCLUDE } });
type Progress = { id: string; done: number; total: number; bytes: number; current: string };

export function Sync() {
  const { sessions, connections } = useApp();
  const [profiles, setProfiles] = useState<SyncProfile[]>([]);
  const [p, setP] = useState(blank);
  const [plan, setPlan] = useState<SyncPlan | null>(null);
  const [report, setReport] = useState<SyncReport | null>(null);
  const [picks, setPicks] = useState<Record<string, Resolution>>({});
  const [busy, setBusy] = useState<{ id: string; what: string } | null>(null);
  const [progress, setProgress] = useState<Progress | null>(null);
  const active = useRef<string | null>(null);
  const load = useCallback(() => void api.syncProfiles().then(setProfiles, fail), []);
  useEffect(load, [load]);
  useEffect(() => {
    const stop = listen<Progress>("sync-progress", (e) => { if (e.payload.id === active.current) setProgress(e.payload); });
    return () => void stop.then((f) => f());
  }, []);
  const up = (v: Partial<SyncProfile>) => { setP((x) => ({ ...x, ...v })); setPlan(null); setReport(null); };
  const opt = (v: Partial<SyncProfile["options"]>) => up({ options: { ...p.options, ...v } });
  const live = isConnected(sessions[p.connectionId]);
  const clean = (): SyncProfile => ({ ...p, options: { ...p.options, exclude: p.options.exclude.map((x) => x.trim()).filter(Boolean) } });

  const work = async (id: string, what: string, run: () => Promise<void>) => {
    active.current = id;
    setBusy({ id, what });
    setProgress(null);
    try { await run(); } catch (e) { fail(e); } finally { active.current = null; setBusy(null); }
  };
  const compare = () => work(crypto.randomUUID(), "Comparing folders…", async () => {
    setReport(null);
    setPicks({});
    setPlan(await api.compare(active.current ?? "", p.connectionId, p.localPath, p.remotePath, clean().options));
  });
  const deletes = plan?.items.filter((i) => i.action.startsWith("delete") && picks[i.rel] !== "skip") ?? [];
  const run = async () => {
    if (!plan) return;
    if (deletes.length && !(await confirm({ title: `Delete ${deletes.length} item${deletes.length === 1 ? "" : "s"}?`, body: "This synchronization deletes files permanently:", items: deletes.map((d) => `${ACTIONS[d.action].label}: ${d.rel}`), confirm: "Synchronize and delete", danger: true }))) return;
    await work(plan.id, "Synchronizing…", async () => {
      setReport(await api.runSync(plan.id, picks, deletes.length > 0));
      setPlan(null);
    });
  };
  const save = async () => {
    try {
      const saved = await api.saveSyncProfile(clean());
      setP(saved);
      load();
      toast("success", `Saved ${saved.name}`);
    } catch (e) { fail(e); }
  };
  const remove = async () => {
    if (await confirm({ title: `Delete the profile ${p.name}?`, body: "No files are changed.", confirm: "Delete" })) await api.deleteSyncProfile(p.id).then(() => { setP(blank()); setPlan(null); load(); }, fail);
  };
  const pick = (rel: string, r: string) => setPicks((s) => (r ? { ...s, [rel]: r as Resolution } : omit(s, rel)));
  const columns: Column<SyncItem>[] = [
    { id: "rel", label: "Item", width: "minmax(0,1fr)", cell: (i) => <span title={i.rel}>{i.rel}{i.isDir && "/"}</span>, sort: (i) => i.rel },
    { id: "action", label: "Action", width: "9rem", cell: (i) => <span className={ACTIONS[i.action].tone}>{ACTIONS[i.action].label}</span>, sort: (i) => i.action },
    { id: "reason", label: "Reason", width: "minmax(0,.8fr)", cell: (i) => <span className="text-muted" title={i.reason}>{i.reason}</span> },
    { id: "size", label: "Size", width: "5rem", align: "right", cell: (i) => (i.isDir ? "" : bytes(i.size)), sort: (i) => i.size },
    { id: "pick", label: "Decision", width: "9rem", cell: (i) => i.action === "blocked" ? "Skip" : (
      <Select aria-label={`Decision for ${i.rel}`} className="h-6 w-full text-xs" value={picks[i.rel] ?? ""} onChange={(e) => pick(i.rel, e.target.value)}>
        {i.action === "conflict" ? <><option value="">Skip</option><option value="keep_local">Use local</option><option value="keep_remote">Use remote</option></> : <><option value="">As planned</option><option value="skip">Skip</option></>}
      </Select>) },
  ];
  const count = plan?.items.filter((i) => i.action !== "blocked" && picks[i.rel] !== "skip" && (i.action !== "conflict" || picks[i.rel])).length ?? 0;
  return (
    <div className="flex h-full">
      <form className="flex w-80 shrink-0 flex-col gap-3 overflow-auto border-r p-3" onSubmit={(e) => { e.preventDefault(); void compare(); }}>
        <Field label="Profile"><Select value={p.id} onChange={(e) => { setP(profiles.find((x) => x.id === e.target.value) ?? blank()); setPlan(null); setReport(null); }}><option value="">New profile</option>{profiles.map((x) => <option key={x.id} value={x.id}>{x.name}</option>)}</Select></Field>
        <Field label="Server" hint={p.connectionId && !live ? "Connect to this server first." : undefined}><Select value={p.connectionId} onChange={(e) => up({ connectionId: e.target.value })}><option value="">Choose a server</option>{connections.map((c) => <option key={c.id} value={c.id}>{c.name}{isConnected(sessions[c.id]) ? "" : " (not connected)"}</option>)}</Select></Field>
        <Field label="Local folder"><span className="flex gap-2"><Input value={p.localPath} onChange={(e) => up({ localPath: e.target.value })} /><Button onClick={() => void open({ directory: true }).then((d) => { if (d) up({ localPath: d }); })}>Browse</Button></span></Field>
        <Field label="Remote folder"><Input value={p.remotePath} placeholder="/srv/app" onChange={(e) => up({ remotePath: e.target.value })} /></Field>
        <Field label="Direction"><Select value={p.options.direction} onChange={(e) => opt({ direction: e.target.value as SyncProfile["options"]["direction"] })}><option value="upload">Local to remote</option><option value="download">Remote to local</option><option value="both">Both ways</option></Select></Field>
        <Field label="Exclude (one pattern per line)"><Textarea rows={6} value={p.options.exclude.join("\n")} onChange={(e) => opt({ exclude: e.target.value.split("\n") })} /></Field>
        <Checkbox checked={p.options.checksum} onChange={(v) => opt({ checksum: v })}>Compare contents (slower)</Checkbox>
        <Checkbox checked={p.options.delete} onChange={(v) => opt({ delete: v })}>Also propagate deletions</Checkbox>
        {p.options.delete && <p className="text-xs text-warn">Files missing on the source are deleted on the other side. You confirm the list before each run.</p>}
        <Button type="submit" variant="primary" disabled={!live || !p.localPath || !p.remotePath || !!busy}>Compare</Button>
        <div className="flex gap-2 border-t pt-3"><Input aria-label="Profile name" placeholder="Profile name" value={p.name} onChange={(e) => setP({ ...p, name: e.target.value })} /><Button disabled={!p.name.trim() || !p.connectionId} onClick={() => void save()}>Save</Button>{p.id && <Button variant="danger" onClick={() => void remove()}>Delete</Button>}</div>
      </form>
      <div className="flex min-w-0 flex-1 flex-col">
        {busy ? (
          <div role="status" className="m-auto w-96 space-y-2 text-center">
            <p>{busy.what}</p>
            {progress && <><div className="h-1 overflow-hidden rounded-full bg-raised"><div className="h-full bg-accent" style={{ width: `${(progress.done / Math.max(1, progress.total)) * 100}%` }} /></div><p className="truncate text-xs text-muted">{progress.done} of {progress.total}, {bytes(progress.bytes)} · {progress.current}</p></>}
            <Button onClick={() => void api.cancelSync(busy.id)}>Cancel</Button>
          </div>
        ) : report ? (
          <div className="selectable space-y-3 overflow-auto p-4">
            <h2 className="font-semibold">{report.cancelled ? "Synchronization cancelled" : report.failures.length ? "Finished with problems" : "Synchronization finished"}</h2>
            <p>{report.uploaded} uploaded, {report.downloaded} downloaded, {report.deleted} deleted, {report.skipped} skipped. {bytes(report.bytes)} in {duration(report.durationMs / 1000)}.</p>
            {report.failures.length > 0 && <ul className="rounded-md border p-2 text-xs">{report.failures.map((f) => <li key={f.rel}><span className="font-mono">{f.rel}</span>: <span className="text-bad">{f.error}</span></li>)}</ul>}
            <Button onClick={() => void compare()}>Compare again</Button>
          </div>
        ) : plan ? (
          <>
            <div className="flex items-center gap-3 border-b px-3 py-2">
              <p className="min-w-0 flex-1 text-xs text-muted">{plan.items.length ? `${plan.items.length} difference${plan.items.length === 1 ? "" : "s"}` : "Both sides match"}, {plan.unchanged} unchanged{plan.extra > 0 && `, ${plan.extra} only on the receiving side (kept)`}{plan.ignoredLinks > 0 && `, ${plan.ignoredLinks} links ignored`}. Nothing has been changed yet.</p>
              <Button variant="primary" disabled={!count} className={cn(deletes.length && "border-bad")} onClick={() => void run()}>Synchronize {count || ""}</Button>
            </div>
            <div className="min-h-0 flex-1">{plan.items.length ? <Table label="Planned changes" rows={plan.items} columns={columns} rowKey={(i) => i.rel} /> : <Empty icon={FolderSync} title="Already in sync" />}</div>
          </>
        ) : <Empty icon={FolderSync} title="Compare two folders">You see every planned change here before anything is copied or deleted.</Empty>}
      </div>
    </div>
  );
}
