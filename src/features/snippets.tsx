import { Empty, PageTitle, SearchInput, StateDot, Toolbar } from "@/components/common";
import { Button, IconButton } from "@/components/ui/button";
import { Dialog } from "@/components/ui/dialog";
import { Checkbox, Field, Input, Textarea } from "@/components/ui/form";
import { Menu } from "@/components/ui/menu";
import { api, AppError } from "@/lib/ipc";
import { dangers, fill, STARTERS, variables } from "@/lib/snippets";
import type { RunResult, Snippet } from "@/lib/types";
import { cn } from "@/lib/utils";
import { confirm, fail, isConnected, toast, useApp } from "@/store/app";
import { insertText } from "@/store/terminals";
import { Code, Ellipsis, Plus, Star, TriangleAlert } from "lucide-react";
import { useCallback, useEffect, useState } from "react";

function Editor({ initial, categories, onDone }: { initial: Snippet; categories: string[]; onDone: (changed: boolean) => void }) {
  const [s, setS] = useState(initial);
  const [error, setError] = useState<string | null>(null);
  const save = () => void api.saveSnippet(s).then(() => onDone(true), (e: unknown) => setError(AppError.from(e).message));
  return (
    <Dialog title={s.id ? "Edit snippet" : "New snippet"} onClose={() => onDone(false)} footer={<><Button onClick={() => onDone(false)}>Cancel</Button><Button variant="primary" onClick={save}>Save</Button></>}>
      <div className="grid grid-cols-2 gap-3">
        {error && <p role="alert" className="col-span-2 text-bad">{error}</p>}
        <Field label="Name"><Input autoFocus value={s.name} onChange={(e) => setS({ ...s, name: e.target.value })} /></Field>
        <Field label="Category"><Input list="categories" value={s.category} onChange={(e) => setS({ ...s, category: e.target.value })} /><datalist id="categories">{categories.map((c) => <option key={c} value={c} />)}</datalist></Field>
        <Field label="Command" className="col-span-2" hint="Use {{name}} or {{name:default}} for values you fill in each time."><Textarea rows={5} value={s.command} onChange={(e) => setS({ ...s, command: e.target.value })} /></Field>
        <Field label="Description" className="col-span-2"><Input value={s.description} onChange={(e) => setS({ ...s, description: e.target.value })} /></Field>
      </div>
    </Dialog>
  );
}

function Runner({ snippet, onClose }: { snippet: Snippet; onClose: () => void }) {
  const sessions = Object.values(useApp((s) => s.sessions)).filter(isConnected);
  const vars = variables(snippet.command);
  const [values, setValues] = useState<Record<string, string>>(() => Object.fromEntries(vars.map((v) => [v.name, v.fallback])));
  const [targets, setTargets] = useState<Set<string>>(new Set());
  const [results, setResults] = useState<RunResult[] | null>(null);
  const [busy, setBusy] = useState(false);
  const command = fill(snippet.command, values);
  const missing = vars.filter((v) => !values[v.name]?.trim());
  const risks = dangers(command);
  const names = sessions.filter((s) => targets.has(s.id)).map((s) => s.name);
  const run = async () => {
    const ok = await confirm({ title: `Run on ${names.length === 1 ? names[0] : `${names.length} servers`}?`, body: `${command}${risks.length ? `\n\nWarning: this command ${risks.join(" and ")}.` : ""}`, items: names, confirm: "Run command", danger: risks.length > 0 });
    if (!ok) return;
    setBusy(true);
    setResults(null);
    try { setResults(await api.runSnippet([...targets], command)); } catch (e) { fail(e); } finally { setBusy(false); }
  };
  const insert = () => {
    if (insertText(command)) {
      onClose();
      useApp.setState({ view: "terminals" });
      toast("info", "Inserted. Press Enter in the terminal to run it.");
    } else toast("warning", "Open a terminal first, then insert the snippet.");
  };
  return (
    <Dialog title={snippet.name} width="max-w-3xl" onClose={onClose} footer={<><Button onClick={onClose}>Close</Button><Button disabled={missing.length > 0} onClick={insert}>Insert into terminal</Button><Button variant="primary" disabled={!targets.size || missing.length > 0 || busy} onClick={() => void run()}>{busy ? "Running…" : `Review and run${targets.size ? ` on ${targets.size}` : ""}`}</Button></>}>
      <div className="space-y-3">
        {vars.length > 0 && <div className="grid grid-cols-2 gap-3">{vars.map((v, i) => <Field key={v.name} label={v.name}><Input autoFocus={i === 0} value={values[v.name] ?? ""} onChange={(e) => setValues({ ...values, [v.name]: e.target.value })} /></Field>)}</div>}
        <div><p className="mb-1 text-xs font-medium text-muted">Exact command</p><pre className="selectable max-h-40 overflow-auto whitespace-pre-wrap break-all rounded-md border bg-bg p-2 font-mono text-xs">{command}</pre></div>
        {risks.length > 0 && <p className="flex items-center gap-2 text-warn"><TriangleAlert className="size-4 shrink-0" />This command {risks.join(" and ")}.</p>}
        <div><p className="mb-1 text-xs font-medium text-muted">Servers</p>{sessions.length ? <div className="flex flex-wrap gap-x-5 gap-y-2">{sessions.map((s) => <Checkbox key={s.id} checked={targets.has(s.id)} onChange={(v) => setTargets((t) => { const n = new Set(t); if (v) n.add(s.id); else n.delete(s.id); return n; })}><span className="inline-flex items-center gap-2"><StateDot session={s} />{s.name}</span></Checkbox>)}</div> : <p className="text-muted">Connect to a server to run this there.</p>}</div>
        {results?.map((r) => (
          <section key={r.sessionId} className="rounded-md border">
            <h3 className="flex items-center justify-between border-b px-2.5 py-1 font-medium">{sessions.find((s) => s.id === r.sessionId)?.name ?? "Server"}<span className={cn("text-xs font-normal", r.code === 0 ? "text-good" : "text-bad")}>{r.error ? "Failed" : `Exit code ${r.code ?? "unknown"}`}</span></h3>
            <pre className="selectable max-h-56 overflow-auto whitespace-pre-wrap break-all p-2 font-mono text-xs">{r.error ?? (r.stdout + (r.stderr ? `\n${r.stderr}` : "") || "(no output)")}{r.truncated && "\n[output cut at 1 MB]"}</pre>
          </section>
        ))}
      </div>
    </Dialog>
  );
}

export function Snippets() {
  const [list, setList] = useState<Snippet[] | null>(null);
  const [q, setQ] = useState("");
  const [category, setCategory] = useState("");
  const [editing, setEditing] = useState<Snippet | null>(null);
  const [running, setRunning] = useState<Snippet | null>(null);
  const load = useCallback(() => void api.snippets().then(setList, fail), []);
  useEffect(load, [load]);
  const categories = [...new Set((list ?? []).map((s) => s.category))];
  const shown = (list ?? []).filter((s) => (!category || (category === "\0" ? s.favorite : s.category === category)) && `${s.name} ${s.command} ${s.description}`.toLowerCase().includes(q.toLowerCase()));
  const fresh = () => setEditing({ id: "", name: "", category: category === "\0" ? "" : category, command: "", description: "", favorite: false });
  const starters = async () => {
    const have = new Set((list ?? []).map((s) => `${s.category}/${s.name}`));
    try { for (const s of STARTERS) if (!have.has(`${s.category}/${s.name}`)) await api.saveSnippet(s); } catch (e) { fail(e); }
    load();
  };
  const remove = async (s: Snippet) => { if (await confirm({ title: `Delete ${s.name}?`, confirm: "Delete" })) await api.deleteSnippet(s.id).then(load, fail); };
  return (
    <div className="flex h-full flex-col">
      <Toolbar><PageTitle>Command Snippets</PageTitle><span className="ml-auto" /><SearchInput value={q} onChange={setQ} placeholder="Search commands" /><Button onClick={() => void starters()}>Add starter set</Button><Button variant="primary" onClick={fresh}><Plus />New snippet</Button></Toolbar>
      {!list ? null : !list.length ? <Empty icon={Code} title="No snippets yet" action={<><Button variant="primary" onClick={() => void starters()}>Add starter set</Button><Button onClick={fresh}><Plus />New snippet</Button></>}>Save commands you use often. The starter set covers Linux, networking, containers, PM2, PostgreSQL, systemd and Git, and only reads information unless its name says otherwise.</Empty> : (
        <div className="flex min-h-0 flex-1">
          <nav aria-label="Categories" className="w-48 shrink-0 overflow-auto border-r p-1.5">{[["", "All"], ["\0", "Favorites"], ...categories.map((c) => [c, c])].map(([k, label]) => <button key={k} type="button" aria-current={category === k} onClick={() => setCategory(k ?? "")} className={cn("block h-7 w-full truncate rounded-md px-2 text-left text-muted hover:bg-raised", category === k && "bg-raised font-medium text-fg")}>{label}</button>)}</nav>
          <ul className="min-w-0 flex-1 overflow-auto">
            {shown.map((s) => (
              <li key={s.id} className="flex items-center gap-3 border-b border-line/60 px-3 py-2" onDoubleClick={() => setRunning(s)}>
                <IconButton label={s.favorite ? "Remove from favorites" : "Add to favorites"} size="iconSm" onClick={() => void api.saveSnippet({ ...s, favorite: !s.favorite }).then(load, fail)}><Star className={cn(s.favorite && "fill-current text-accent-text")} /></IconButton>
                <div className="min-w-0 flex-1"><p className="truncate font-medium">{s.name}{s.description && <span className="ml-2 font-normal text-muted">{s.description}</span>}</p><p className="truncate font-mono text-xs text-muted" title={s.command}>{s.command}</p></div>
                <Button size="sm" onClick={() => setRunning(s)}>Use</Button>
                <Menu items={[{ label: "Edit", run: () => setEditing(s) }, { label: "Delete", danger: true, run: () => void remove(s) }]}><IconButton label={`More actions for ${s.name}`} size="iconSm"><Ellipsis /></IconButton></Menu>
              </li>
            ))}
            {!shown.length && <Empty icon={Code} title="Nothing matches" />}
          </ul>
        </div>
      )}
      {editing && <Editor initial={editing} categories={categories} onDone={(c) => { setEditing(null); if (c) load(); }} />}
      {running && <Runner snippet={running} onClose={() => setRunning(null)} />}
    </div>
  );
}
