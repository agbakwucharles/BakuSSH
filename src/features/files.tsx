import { Empty, ErrorState, Spinner } from "@/components/common";
import { Button, IconButton } from "@/components/ui/button";
import { Dialog } from "@/components/ui/dialog";
import { Checkbox, Input, Select, Textarea } from "@/components/ui/form";
import { ContextMenu, type MenuItem } from "@/components/ui/menu";
import { api, AppError } from "@/lib/ipc";
import type { Entry, ExternalEdit, FileContent, Policy, TransferSpec } from "@/lib/types";
import { bytes, cn, crumbs, date, isFolder, modeString, sortEntries, type SortKey } from "@/lib/utils";
import { askText, confirm, fail, isConnected, saveSettings, toast, uploadExternal, useApp } from "@/store/app";
import { useVirtualizer } from "@tanstack/react-virtual";
import { listen } from "@tauri-apps/api/event";
import { ArrowDown, ArrowLeft, ArrowRight, ArrowUp, Eye, EyeOff, File, FilePlus, Folder, FolderPlus, FolderSearch, House, Link2, RefreshCw, Search } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Group, Panel, Separator } from "react-resizable-panels";

type Endpoint = string | null;
interface Clip { session: Endpoint; paths: string[]; cut: boolean }
interface Drag { from: string; session: Endpoint; paths: string[]; label: string }

/** Ask about existing files once, then queue everything with that answer. */
export async function startTransfer(specs: Omit<TransferSpec, "policy">[], onConflict: (names: string[]) => Promise<Policy | null>) {
  if (!specs.length) return;
  try {
    const names = await api.transferConflicts(specs.map((s) => ({ ...s, policy: "fail" })));
    const policy = names.length ? await onConflict(names) : "fail";
    if (!policy) return;
    await api.transfer(specs.map((s) => ({ ...s, policy })));
  } catch (e) {
    fail(e);
  }
}

function ConflictDialog({ names, done }: { names: string[]; done: (p: Policy | null) => void }) {
  return (
    <Dialog title={names.length === 1 ? "This item already exists" : `${names.length} items already exist`} onClose={() => done(null)} width="max-w-md" footer={
      <><Button onClick={() => done(null)}>Cancel</Button><Button onClick={() => done("skip")}>Skip existing</Button><Button onClick={() => done("rename")}>Keep both</Button><Button variant="primary" onClick={() => done("overwrite")}>Replace</Button></>
    }>
      <p>The destination already contains:</p>
      <ul className="selectable my-2 max-h-40 overflow-auto rounded-md border bg-bg p-2 font-mono text-xs">{names.map((n) => <li key={n} className="truncate">{n}</li>)}</ul>
      <p className="text-xs text-muted">Folders are merged. The choice applies to every file inside them.</p>
    </Dialog>
  );
}

function PermissionsDialog({ session, entries, onDone }: { session: Endpoint; entries: Entry[]; onDone: (changed: boolean) => void }) {
  const [mode, setMode] = useState(entries[0]?.mode ?? 0o644);
  const apply = () => void api.chmod(session, entries.map((e) => e.path), mode).then(() => onDone(true), fail);
  return (
    <Dialog title={entries.length === 1 ? `Permissions of ${entries[0]?.name}` : `Permissions of ${entries.length} items`} width="max-w-sm" onClose={() => onDone(false)} footer={
      <><Button onClick={() => onDone(false)}>Cancel</Button><Button variant="primary" onClick={apply}>Apply</Button></>
    }>
      <div className="grid grid-cols-4 gap-y-2">
        <span />{["Read", "Write", "Execute"].map((h) => <span key={h} className="text-xs text-muted">{h}</span>)}
        {(["Owner", "Group", "Others"] as const).map((who, i) => [
          <span key={who}>{who}</span>,
          ...[4, 2, 1].map((bit) => {
            const mask = bit << ((2 - i) * 3);
            return <Checkbox key={`${who}${bit}`} label={`${who} ${{ 4: "read", 2: "write", 1: "execute" }[bit]}`} checked={(mode & mask) !== 0} onChange={(v) => setMode((m) => (v ? m | mask : m & ~mask))} />;
          }),
        ])}
      </div>
      <label className="mt-3 flex items-center gap-2 text-muted">Octal
        <Input className="w-20 font-mono" value={mode.toString(8).padStart(3, "0")} onChange={(e) => /^[0-7]{0,4}$/.test(e.target.value) && setMode(parseInt(e.target.value || "0", 8))} />
      </label>
      {entries[0]?.owner && <p className="mt-2 text-xs text-muted">Owned by {entries[0].owner}:{entries[0].group}</p>}
    </Dialog>
  );
}

function FileDialog({ session, entry, edit, onClose }: { session: Endpoint; entry: Entry; edit: boolean; onClose: (changed: boolean) => void }) {
  const [file, setFile] = useState<FileContent | null>(null);
  const [text, setText] = useState("");
  const [error, setError] = useState<AppError | null>(null);
  const [saving, setSaving] = useState(false);
  const [saved, setSaved] = useState(false);
  const base = useRef("");
  useEffect(() => {
    let live = true;
    api.readFile(session, entry.path, edit).then((f) => {
      if (!live) return;
      // Text areas turn CRLF into LF, so remember what the file used.
      base.current = (f.text ?? "").replaceAll("\r\n", "\n");
      setText(base.current);
      setFile(f);
    }, (e: unknown) => live && setError(AppError.from(e)));
    return () => { live = false; };
  }, [session, entry.path, edit]);
  const dirty = edit && text !== base.current;
  const save = async (force = false) => {
    if (!file) return;
    setSaving(true);
    try {
      const out = file.text?.includes("\r\n") ? text.replaceAll("\n", "\r\n") : text;
      const e = await api.writeFile(session, entry.path, out, file, force);
      base.current = text;
      setFile({ ...file, text: out, size: e.size, mtime: e.mtime });
      setSaved(true);
      toast("success", `Saved ${entry.name}`);
    } catch (e) {
      const err = AppError.from(e);
      if (err.kind === "conflict" && !force && (await confirm({ title: "Replace the newer version?", body: err.message, confirm: "Replace", danger: true }))) await save(true);
      else if (err.kind !== "conflict") fail(e);
    } finally {
      setSaving(false);
    }
  };
  const close = async () => {
    if (!dirty || (await confirm({ title: "Discard your changes?", body: `${entry.name} has unsaved changes.`, confirm: "Discard", danger: true }))) onClose(saved);
  };
  return (
    <Dialog title={`${entry.name}${dirty ? " (unsaved)" : ""}`} width="max-w-5xl" onClose={() => void close()} footer={
      <><span className="mr-auto text-xs text-muted">{file && `${bytes(file.size)} · ${date(file.mtime)}`}{file?.truncated && " · showing the first 256 KB"}</span>
        <Button onClick={() => void close()}>Close</Button>{edit && <Button variant="primary" disabled={!dirty || saving} onClick={() => void save()}>Save</Button>}</>
    }>
      {error ? <ErrorState error={error} /> : !file ? <Spinner /> : file.kind === "image" && file.dataUrl ? <img src={file.dataUrl} alt={entry.name} className="mx-auto max-h-[65vh] object-contain" />
        : file.kind === "binary" ? <Empty icon={File} title="No preview">This is not a text or image file that can be shown here. Download it to open it.</Empty>
        : edit ? <Textarea autoFocus aria-label={`Contents of ${entry.name}`} className="h-[65vh] resize-none" value={text} onChange={(e) => setText(e.target.value)} onKeyDown={(e) => { if ((e.metaKey || e.ctrlKey) && e.key === "s") { e.preventDefault(); if (dirty) void save(); } }} />
        : <pre className="selectable max-h-[65vh] overflow-auto whitespace-pre-wrap break-words font-mono text-xs leading-5">{file.text}</pre>}
    </Dialog>
  );
}

interface PaneProps {
  id: string;
  session: Endpoint;
  path: string | null;
  onChange: (session: Endpoint, path: string | null) => void;
  clip: Clip | null;
  setClip: (c: Clip | null) => void;
  /** Send items from another endpoint into this folder. */
  receive: (from: Endpoint, paths: string[], dir: string) => void;
  sendAcross: (paths: string[]) => void;
  startDrag: (e: React.PointerEvent, d: Drag) => void;
  dropping: boolean;
  version: number;
  onExternal: () => void;
}

/** Narrow panes drop the owner first, then the permissions, so names stay readable. */
const COLS = "grid-cols-[minmax(0,1fr)_5rem_9.5rem] @lg:grid-cols-[minmax(0,1fr)_5rem_9.5rem_6rem] @2xl:grid-cols-[minmax(0,1fr)_5rem_9.5rem_6rem_7rem]";

function FilePane({ id, session, path, onChange, clip, setClip, receive, sendAcross, startDrag, dropping, version, onExternal }: PaneProps) {
  const { sessions, settings, transfers } = useApp();
  const [listing, setListing] = useState<{ session: Endpoint; path: string; entries: Entry[] } | null>(null);
  const [error, setError] = useState<AppError | null>(null);
  const [loading, setLoading] = useState(false);
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [anchor, setAnchor] = useState<string | null>(null);
  const [filter, setFilter] = useState("");
  const [found, setFound] = useState<{ query: string; entries: Entry[]; truncated: boolean } | null>(null);
  const [searching, setSearching] = useState(false);
  const [sort, setSort] = useState<{ key: SortKey; desc: boolean }>({ key: "name", desc: false });
  const [back, setBack] = useState<string[]>([]);
  const [forward, setForward] = useState<string[]>([]);
  const [typing, setTyping] = useState<string | null>(null);
  const [dialog, setDialog] = useState<{ kind: "view" | "edit" | "mode"; entries: Entry[] } | null>(null);
  const ticket = useRef(0);
  const scroller = useRef<HTMLDivElement>(null);
  const trailEnd = useRef<HTMLElement>(null);
  const hidden = settings?.showHidden ?? false;
  const ready = session === null || isConnected(sessions[session]);

  const load = useCallback(async () => {
    if (!ready) return;
    const mine = ++ticket.current;
    setLoading(true);
    try {
      const l = await api.list(session, path);
      if (mine !== ticket.current) return;
      setListing({ ...l, session });
      setSelected((s) => new Set(l.entries.filter((e) => s.has(e.path)).map((e) => e.path)));
      setError(null);
    } catch (e) {
      if (mine === ticket.current) setError(AppError.from(e));
    } finally {
      if (mine === ticket.current) setLoading(false);
    }
  }, [session, path, ready]);
  useEffect(() => { void load(); }, [load, version]);
  // Show a finished upload without a manual refresh.
  const arrived = Object.values(transfers).filter((t) => t.dstSession === session && t.dstDir === listing?.path && t.status === "done").length;
  useEffect(() => { if (arrived) void load(); }, [arrived, load]);

  const here = listing?.session === session ? listing.path : null;
  const go = (to: string, record = true) => {
    if (record && here && to !== here) {
      setBack((b) => [...b.slice(-49), here]);
      setForward([]);
    }
    setFilter("");
    setFound(null);
    setTyping(null);
    setSelected(new Set());
    onChange(session, to);
  };
  const entries = useMemo(() => {
    const list = found ? found.entries : (listing?.entries ?? []).filter((e) => (hidden || !e.name.startsWith(".")) && e.name.toLowerCase().includes(filter.toLowerCase()));
    return sortEntries(list, sort.key, sort.desc);
  }, [listing, found, filter, hidden, sort]);
  const chosen = entries.filter((e) => selected.has(e.path));
  const virtual = useVirtualizer({ count: entries.length, getScrollElement: () => scroller.current, estimateSize: () => 26, overscan: 15 });

  const act = async (p: Promise<unknown>) => {
    try { await p; } catch (e) { fail(e); }
    await load();
  };
  const create = async (folder: boolean) => {
    if (!here) return;
    const name = await askText({ title: folder ? "New folder" : "New file", confirm: "Create", input: { label: "Name" } });
    if (name) await act(api.create(session, here, name, folder));
  };
  const rename = async (e: Entry) => {
    const name = await askText({ title: `Rename ${e.name}`, confirm: "Rename", input: { label: "New name", value: e.name } });
    if (name && name !== e.name) await act(api.rename(session, e.path, name));
  };
  const remove = async (list: Entry[]) => {
    const where = session === null ? "this computer" : (sessions[session]?.name ?? "the server");
    const ok = await confirm({ title: list.length === 1 ? `Delete ${list[0]?.name}?` : `Delete ${list.length} items?`, body: `This permanently deletes from ${where}. Folders are deleted with everything in them. Links are removed, not what they point to.`, items: list.map((e) => e.path), confirm: "Delete", danger: true });
    if (ok) await act(api.remove(session, list.map((e) => e.path)));
  };
  const paste = async () => {
    if (!clip || !here) return;
    if (clip.session !== session) return receive(clip.session, clip.paths, here);
    await act(api.relocate(session, clip.paths, here, !clip.cut));
    if (clip.cut) setClip(null);
  };
  const activate = (e: Entry) => (isFolder(e) ? go(e.path) : setDialog({ kind: "view", entries: [e] }));
  const search = async () => {
    if (!here || !filter.trim()) return;
    setSearching(true);
    try {
      const r = await api.search(session, here, filter);
      setFound({ query: filter, ...r });
    } catch (e) { fail(e); } finally { setSearching(false); }
  };
  const pick = (e: Entry, ev: { shiftKey: boolean; metaKey: boolean; ctrlKey: boolean }) => {
    if (ev.shiftKey && anchor) {
      const [a, b] = [entries.findIndex((x) => x.path === anchor), entries.indexOf(e)].sort((x, y) => x - y);
      if (a !== undefined && b !== undefined && a >= 0) return setSelected(new Set(entries.slice(a, b + 1).map((x) => x.path)));
    }
    setAnchor(e.path);
    if (ev.metaKey || ev.ctrlKey) setSelected((s) => { const n = new Set(s); if (!n.delete(e.path)) n.add(e.path); return n; });
    else setSelected(new Set([e.path]));
  };
  const one = chosen.length === 1 ? chosen[0] : undefined;
  const pasteItem: MenuItem = { label: "Paste", disabled: !clip, run: () => void paste() };
  const menu: MenuItem[] = chosen.length ? [
    ...(one ? [{ label: isFolder(one) ? "Open" : "Preview", run: () => activate(one) } as MenuItem] : []),
    ...(one && !isFolder(one) ? [{ label: "Edit", run: () => setDialog({ kind: "edit", entries: [one] }) } as MenuItem] : []),
    ...(one && !isFolder(one) && session ? [{ label: "Open in external editor", run: () => void api.openExternal(session, one.path).then(() => { onExternal(); toast("info", "Opened in your editor. You will be asked to upload after each save."); }, fail) } as MenuItem] : []),
    { label: "Send to other pane", run: () => sendAcross(chosen.map((e) => e.path)) }, "-",
    { label: "Cut", run: () => setClip({ session, paths: chosen.map((e) => e.path), cut: true }) }, { label: "Copy", run: () => setClip({ session, paths: chosen.map((e) => e.path), cut: false }) }, pasteItem, "-",
    ...(one ? [{ label: "Rename", run: () => void rename(one) } as MenuItem] : []),
    { label: "Permissions", disabled: chosen[0]?.mode === null, run: () => setDialog({ kind: "mode", entries: chosen }) },
    { label: "Delete", danger: true, run: () => void remove(chosen) },
  ] : [pasteItem, "-", { label: "New file", run: () => void create(false) }, { label: "New folder", run: () => void create(true) }, "-", { label: "Refresh", run: () => void load() }];

  const onKey = (ev: React.KeyboardEvent) => {
    if ((ev.target as HTMLElement).tagName === "INPUT") return;
    const i = one ? entries.indexOf(one) : -1;
    const move = (n: number) => { const e = entries[Math.min(entries.length - 1, Math.max(0, n))]; if (e) { pick(e, { shiftKey: false, metaKey: false, ctrlKey: false }); virtual.scrollToIndex(entries.indexOf(e)); } };
    const cmd = ev.metaKey || ev.ctrlKey;
    const keys: Record<string, () => void> = {
      ArrowDown: () => move(i + 1), ArrowUp: () => move(i - 1), Enter: () => one && activate(one), Backspace: () => up && go(up), Delete: () => chosen.length && void remove(chosen), F2: () => one && void rename(one), F5: () => void load(),
      ...(cmd ? { a: () => setSelected(new Set(entries.map((e) => e.path))), c: () => chosen.length && setClip({ session, paths: chosen.map((e) => e.path), cut: false }), x: () => chosen.length && setClip({ session, paths: chosen.map((e) => e.path), cut: true }), v: () => void paste() } : {}),
    };
    const run = keys[ev.key];
    if (run) { ev.preventDefault(); run(); }
  };
  const trail = here ? crumbs(here) : [];
  // A long path shows its end, which is the folder you are in.
  useEffect(() => { trailEnd.current?.scrollTo({ left: trailEnd.current.scrollWidth }); }, [here, typing]);
  const up = trail.at(-2)?.path;
  const header = (key: SortKey, label: string, right = false) => (
    <button type="button" className={cn("flex items-center gap-1 truncate hover:text-fg", right && "justify-end")} onClick={() => setSort((s) => ({ key, desc: s.key === key && !s.desc }))}>
      {label}{sort.key === key && (sort.desc ? <ArrowDown className="size-3" /> : <ArrowUp className="size-3" />)}
    </button>
  );
  return (
    <section aria-label={session === null ? "Local files" : `Files on ${sessions[session]?.name ?? "server"}`} data-pane={id} className={cn("@container flex h-full min-w-0 flex-col bg-bg", dropping && "outline-2 -outline-offset-2 outline-accent")}>
      <div className="flex h-9 shrink-0 items-center gap-0.5 border-b bg-panel px-1.5">
        <Select aria-label="Location" className="mr-1 max-w-36" value={session ?? ""} onChange={(e) => { setBack([]); setForward([]); setListing(null); setFound(null); setError(null); onChange(e.target.value || null, null); }}>
          <option value="">This computer</option>
          {Object.values(sessions).filter((s) => isConnected(s) || s.id === session).map((s) => <option key={s.id} value={s.id}>{s.name}</option>)}
        </Select>
        <IconButton label="Back" size="iconSm" disabled={!back.length} onClick={() => { const p = back.at(-1); if (p && here) { setBack(back.slice(0, -1)); setForward([here, ...forward]); go(p, false); } }}><ArrowLeft /></IconButton>
        <IconButton label="Forward" size="iconSm" disabled={!forward.length} onClick={() => { const p = forward[0]; if (p && here) { setForward(forward.slice(1)); setBack([...back, here]); go(p, false); } }}><ArrowRight /></IconButton>
        <IconButton label="Parent folder" size="iconSm" disabled={!up} onClick={() => up && go(up)}><ArrowUp /></IconButton>
        <IconButton label="Home folder" size="iconSm" onClick={() => go("")}><House /></IconButton>
        <IconButton label="Refresh" size="iconSm" onClick={() => void load()}><RefreshCw className={cn(loading && "animate-spin")} /></IconButton>
        <span className="ml-auto" />
        <IconButton label="New file" size="iconSm" disabled={!here} onClick={() => void create(false)}><FilePlus /></IconButton>
        <IconButton label="New folder" size="iconSm" disabled={!here} onClick={() => void create(true)}><FolderPlus /></IconButton>
        <IconButton label={hidden ? "Hide hidden files" : "Show hidden files"} size="iconSm" aria-pressed={hidden} onClick={() => void saveSettings({ showHidden: !hidden })}>{hidden ? <Eye /> : <EyeOff />}</IconButton>
      </div>
      <div className="flex h-8 shrink-0 items-center gap-2 border-b px-2">
        {typing !== null ? (
          <Input autoFocus aria-label="Path" className="h-6 flex-1 font-mono text-xs" value={typing} onChange={(e) => setTyping(e.target.value)} onBlur={() => setTyping(null)} onKeyDown={(e) => { if (e.key === "Enter") go(typing); if (e.key === "Escape") setTyping(null); }} />
        ) : (
          <nav ref={trailEnd} aria-label="Path" className="flex min-w-0 flex-1 items-center overflow-x-auto font-mono text-xs" onDoubleClick={() => setTyping(here ?? "")} title="Double-click to type a path">
            {trail.map((c, i) => <span key={c.path} className="flex shrink-0 items-center">{i > 1 && <span className="text-muted">/</span>}<button type="button" className="rounded-sm px-1 py-0.5 hover:bg-raised" onClick={() => go(c.path)}>{c.label}</button></span>)}
          </nav>
        )}
        <div className="relative w-40 shrink-0">
          <Search className="pointer-events-none absolute left-1.5 top-1.5 size-3 text-muted" />
          <Input aria-label="Filter this folder. Press Enter to search below it" title="Filters this folder. Press Enter to search subfolders." placeholder="Filter, Enter to search" className="h-6 pl-6 text-xs" value={filter}
            onChange={(e) => { setFilter(e.target.value); if (found) setFound(null); }} onKeyDown={(e) => { if (e.key === "Enter") void search(); if (e.key === "Escape") { setFilter(""); setFound(null); } }} />
        </div>
      </div>
      {(found || searching) && (
        <div className="flex h-7 shrink-0 items-center gap-2 border-b bg-raised px-2 text-xs"><FolderSearch className="size-3.5" />
          {searching ? "Searching subfolders…" : `${found?.entries.length} found for "${found?.query}"${found?.truncated ? " (stopped early, narrow the search)" : ""}`}
          <Button size="sm" className="ml-auto h-5" onClick={() => { if (searching) void api.cancelSearch(); setFound(null); }}>{searching ? "Stop" : "Clear"}</Button>
        </div>
      )}
      <ContextMenu items={menu}>
        <div ref={scroller} tabIndex={0} role="listbox" aria-multiselectable aria-label="Files" className="min-h-0 flex-1 overflow-auto outline-none" onKeyDown={onKey}
          onMouseDown={(e) => { if (e.target === e.currentTarget) setSelected(new Set()); }}>
          {ready && listing && !error && <div className={cn("sticky top-0 z-10 grid h-6 items-center gap-3 border-b bg-panel px-2.5 text-xs text-muted", COLS)}>{header("name", "Name")}{header("size", "Size", true)}{header("mtime", "Modified")}<span className="hidden @lg:contents">{header("type", "Permissions")}</span><span className="hidden @2xl:block">Owner</span></div>}
          {!ready ? <Empty icon={Folder} title="This server is not connected" /> : error ? <ErrorState error={error} retry={() => void load()} /> : !listing ? <Spinner /> : !entries.length ? <Empty icon={Folder} title={filter || found ? "Nothing matches" : "This folder is empty"} /> : (
            <div style={{ height: virtual.getTotalSize(), position: "relative" }}>
              {virtual.getVirtualItems().map((v) => {
                const e = entries[v.index];
                if (!e) return null;
                const on = selected.has(e.path);
                const Icon = isFolder(e) ? Folder : e.kind === "symlink" ? Link2 : File;
                return (
                  <div key={e.path} role="option" aria-selected={on} style={{ position: "absolute", top: 0, left: 0, right: 0, height: 26, transform: `translateY(${v.start}px)` }}
                    className={cn("grid items-center gap-3 px-2.5", COLS, on ? "bg-raised" : "hover:bg-raised/50", clip?.cut && clip.session === session && clip.paths.includes(e.path) && "opacity-50")}
                    onClick={(ev) => pick(e, ev)} onDoubleClick={() => activate(e)} onContextMenu={() => { if (!on) pick(e, { shiftKey: false, metaKey: false, ctrlKey: false }); }}
                    onPointerDown={(ev) => { if (ev.button === 0) { const paths = on ? chosen.map((c) => c.path) : [e.path]; startDrag(ev, { from: id, session, paths, label: paths.length === 1 ? e.name : `${paths.length} items` }); } }}>
                    <span className="flex min-w-0 items-center gap-2" title={e.linkTarget ? `${e.name} → ${e.linkTarget}` : found ? e.path : e.name}>
                      <Icon className={cn("size-3.5 shrink-0", isFolder(e) ? "text-accent-text" : "text-muted")} /><span className="truncate">{found ? e.path.slice((here?.length ?? 0) + 1) : e.name}</span>
                      {e.linkTarget && <span className="truncate text-xs text-muted">→ {e.linkTarget}</span>}
                    </span>
                    <span className="truncate text-right text-xs tabular-nums text-muted">{isFolder(e) ? "" : bytes(e.size)}</span>
                    <span className="truncate text-xs text-muted">{date(e.mtime)}</span>
                    <span className="hidden truncate font-mono text-xs text-muted @lg:block">{modeString(e)}</span>
                    <span className="hidden truncate text-xs text-muted @2xl:block">{e.uid === null ? "" : `${e.owner ?? e.uid}:${e.group ?? e.gid}`}</span>
                  </div>
                );
              })}
            </div>
          )}
        </div>
      </ContextMenu>
      <div className="flex h-6 shrink-0 items-center border-t px-2.5 text-xs text-muted">{chosen.length ? `${chosen.length} selected, ${bytes(chosen.reduce((n, e) => n + (isFolder(e) ? 0 : e.size), 0))}` : `${entries.length} item${entries.length === 1 ? "" : "s"}`}</div>
      {dialog?.kind === "mode" && <PermissionsDialog session={session} entries={dialog.entries} onDone={(c) => { setDialog(null); if (c) void load(); }} />}
      {(dialog?.kind === "view" || dialog?.kind === "edit") && dialog.entries[0] && <FileDialog session={session} entry={dialog.entries[0]} edit={dialog.kind === "edit"} onClose={(c) => { setDialog(null); if (c) void load(); }} />}
    </section>
  );
}

interface Side { session: Endpoint; path: string | null }

export function Files({ id, server }: { id: string; server?: string }) {
  const firstRemote = useApp((s) => Object.values(s.sessions).find(isConnected)?.id ?? null);
  const [sides, setSides] = useState<[Side, Side]>([{ session: null, path: null }, { session: server ?? firstRemote, path: null }]);
  const [clip, setClip] = useState<Clip | null>(null);
  const [conflict, setConflict] = useState<{ names: string[]; done: (p: Policy | null) => void } | null>(null);
  const [drag, setDrag] = useState<(Drag & { x: number; y: number; over: string | null }) | null>(null);
  const [osDrop, setOsDrop] = useState<string | null>(null);
  const [version, setVersion] = useState(0);
  const [edits, setEdits] = useState<ExternalEdit[]>([]);
  const loadEdits = useCallback(() => void api.externalEdits().then(setEdits, fail), []);
  useEffect(loadEdits, [loadEdits]);
  const change = (i: 0 | 1) => (session: Endpoint, path: string | null) => setSides((s) => (i === 0 ? [{ session, path }, s[1]] : [s[0], { session, path }]));

  const send = useCallback((from: Endpoint, paths: string[], to: Side) => {
    void (async () => {
      const dir = (await api.list(to.session, to.path)).path;
      await startTransfer(paths.map((srcPath) => ({ srcSession: from, srcPath, dstSession: to.session, dstDir: dir })), (names) => new Promise((done) => setConflict({ names, done: (p) => { setConflict(null); done(p); } })));
    })().catch(fail);
  }, []);
  const latest = useRef(sides);
  useEffect(() => { latest.current = sides; }, [sides]);

  // Pointer-based dragging works the same in every platform's web view.
  const startDrag = (e: React.PointerEvent, d: Drag) => {
    const { clientX: x0, clientY: y0 } = e;
    let moving = false;
    const over = (ev: PointerEvent) => document.elementFromPoint(ev.clientX, ev.clientY)?.closest<HTMLElement>("[data-pane]")?.dataset["pane"] ?? null;
    const move = (ev: PointerEvent) => {
      if (!moving && Math.hypot(ev.clientX - x0, ev.clientY - y0) < 6) return;
      moving = true;
      setDrag({ ...d, x: ev.clientX, y: ev.clientY, over: over(ev) });
    };
    const end = (ev: PointerEvent) => {
      stop();
      const target = over(ev);
      if (moving && target && target !== d.from) send(d.session, d.paths, latest.current[target === "left" ? 0 : 1]);
    };
    const cancel = (ev: KeyboardEvent) => ev.key === "Escape" && stop();
    const stop = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", end);
      window.removeEventListener("keydown", cancel);
      setDrag(null);
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", end);
    window.addEventListener("keydown", cancel);
  };

  // Files dragged in from the desktop.
  useEffect(() => {
    type P = { paths?: string[]; position: { x: number; y: number } };
    const at = (p: P) => document.elementFromPoint(p.position.x / devicePixelRatio, p.position.y / devicePixelRatio)?.closest<HTMLElement>("[data-pane]")?.dataset["pane"] ?? null;
    const stops = Promise.all([
      listen<P>("tauri://drag-over", (e) => setOsDrop(at(e.payload))),
      listen("tauri://drag-leave", () => setOsDrop(null)),
      listen<P>("tauri://drag-drop", (e) => {
        setOsDrop(null);
        const pane = at(e.payload);
        if (pane && e.payload.paths?.length) send(null, e.payload.paths, latest.current[pane === "left" ? 0 : 1]);
      }),
    ]);
    return () => void stops.then((s) => s.forEach((f) => f()));
  }, [send]);

  const pane = (i: 0 | 1) => {
    const name = i === 0 ? "left" : "right";
    const other = sides[i === 0 ? 1 : 0];
    return (
      <FilePane id={name} session={sides[i].session} path={sides[i].path} onChange={change(i)} clip={clip} setClip={setClip} version={version} onExternal={loadEdits}
        receive={(from, paths, dir) => send(from, paths, { session: sides[i].session, path: dir })}
        sendAcross={(paths) => { send(sides[i].session, paths, other); setVersion((v) => v + 1); }} startDrag={startDrag} dropping={osDrop === name || (drag?.over === name && drag.from !== name)} />
    );
  };
  return (
    <div className="flex h-full flex-col">
      {edits.length > 0 && (
        <ul aria-label="Files open in an external editor" className="max-h-24 shrink-0 overflow-auto border-b bg-raised px-3 py-1 text-xs">
          {edits.map((e) => (
            <li key={e.id} className="flex items-center gap-2 py-0.5"><span className="truncate">Open in your editor: <span className="font-mono">{e.path}</span></span>
              <Button size="sm" className="ml-auto h-5" onClick={() => void uploadExternal(e.id, e.path)}>Upload</Button>
              <Button size="sm" className="h-5" title="Deletes the local copy" onClick={() => void confirm({ title: "Stop editing this file?", body: "The local copy is deleted. Changes you have not uploaded are lost.", confirm: "Stop editing", danger: true }).then((ok) => (ok ? api.closeExternal(e.id).then(loadEdits) : undefined)).catch(fail)}>Stop</Button>
            </li>
          ))}
        </ul>
      )}
      <Group orientation="horizontal" id={id} className="min-h-0 flex-1">
        <Panel id="left" minSize="25%" defaultSize="50%">{pane(0)}</Panel>
        <Separator className="w-1 bg-line transition-colors hover:bg-accent" />
        <Panel id="right" minSize="25%" defaultSize="50%">{pane(1)}</Panel>
      </Group>
      {drag && <div className="pointer-events-none fixed z-50 rounded-md border bg-panel px-2 py-1 text-xs shadow-xl" style={{ left: drag.x + 12, top: drag.y + 8 }}>{drag.label}</div>}
      {conflict && <ConflictDialog {...conflict} />}
    </div>
  );
}
