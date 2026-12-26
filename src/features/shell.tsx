import { StateDot, stateLabel } from "@/components/common";
import { Button, IconButton } from "@/components/ui/button";
import { Input } from "@/components/ui/form";
import { ACTIONS, pretty } from "@/lib/keys";
import { cn, parseTarget } from "@/lib/utils";
import { closeSession, connect, isConnected, openServer, quickConnect, toast, useApp, type View } from "@/store/app";
import { openTab } from "@/store/terminals";
import { ArrowLeftRight, Cable, Code, FolderOpen, LayoutDashboard, PanelLeftClose, PanelLeftOpen, Search, Server, Settings, SquareTerminal, X, Zap } from "lucide-react";
import { useState } from "react";

const NAV: { view: View; label: string; icon: typeof Server }[] = [
  { view: "dashboard", label: "Dashboard", icon: LayoutDashboard },
  { view: "connections", label: "Connections", icon: Server },
  { view: "terminals", label: "Terminals", icon: SquareTerminal },
  { view: "files", label: "File Explorer", icon: FolderOpen },
  { view: "transfers", label: "Transfers", icon: ArrowLeftRight },
  { view: "snippets", label: "Command Snippets", icon: Code },
  { view: "tunnels", label: "SSH Tunnels", icon: Cable },
  { view: "settings", label: "Settings", icon: Settings },
];

export function Sidebar() {
  const { view, sidebar, set, transfers, tunnels } = useApp();
  const counts: Partial<Record<View, number>> = {
    transfers: Object.values(transfers).filter((t) => t.status === "running" || t.status === "queued").length,
    tunnels: Object.values(tunnels).filter((t) => t.status === "active").length,
  };
  return (
    <nav aria-label="Main" className={cn("flex shrink-0 flex-col gap-0.5 border-r bg-panel p-1.5 transition-[width]", sidebar ? "w-48" : "w-11")}>
      {NAV.map(({ view: v, label, icon: Icon }) => (
        <button key={v} type="button" aria-current={view === v ? "page" : undefined} aria-label={label} title={sidebar ? undefined : label} onClick={() => set({ view: v })}
          className={cn("relative flex h-7.5 items-center gap-2.5 rounded-md px-2 text-muted transition-colors hover:bg-raised hover:text-fg",
            view === v && "bg-raised font-medium text-fg before:absolute before:inset-y-1.5 before:-left-1.5 before:w-0.5 before:bg-accent")}>
          <Icon className="size-4 shrink-0" />
          {sidebar && <span className="truncate">{label}</span>}
          {sidebar && !!counts[v] && <span className="ml-auto text-xs tabular-nums">{counts[v]}</span>}
        </button>
      ))}
      <div className="mt-auto">
        <IconButton label={sidebar ? "Collapse sidebar" : "Expand sidebar"} onClick={() => set({ sidebar: !sidebar })}>{sidebar ? <PanelLeftClose /> : <PanelLeftOpen />}</IconButton>
      </div>
    </nav>
  );
}

function ConnectionSearch() {
  const { connections, settings, sessions } = useApp();
  const [q, setQ] = useState("");
  const [open, setOpen] = useState(false);
  const [index, setIndex] = useState(0);
  const text = q.trim().toLowerCase();
  const hits = connections.filter((c) => `${c.name} ${c.username}@${c.host}`.toLowerCase().includes(text)).slice(0, 8);
  const target = q.includes("@") || q.includes(".") ? parseTarget(q, settings?.defaultPort ?? 22, settings?.defaultUsername ?? "") : null;
  const options = [...hits.map((c) => ({ key: c.id, label: c.name, detail: `${c.username}@${c.host}`, run: () => void connect(c.id) })),
    ...(target ? [{ key: "quick", label: `Quick connect to ${target.name}`, detail: `port ${target.port}`, run: () => void quickConnect(target) }] : [])];
  const pick = (i: number) => {
    const o = options[i];
    if (!o) {
      if (q.trim()) toast("warning", "Type a saved name, or user@host:port to connect directly.");
      return;
    }
    o.run();
    setQ("");
    setOpen(false);
    (document.activeElement as HTMLElement | null)?.blur();
  };
  return (
    <div className="relative w-80">
      <Search className="pointer-events-none absolute left-2 top-1.5 size-4 text-muted" />
      <Input id="connection-search" role="combobox" aria-expanded={open} aria-controls="connection-options" aria-label="Search connections or quick connect"
        aria-activedescendant={open && options[index] ? `opt-${index}` : undefined}
        placeholder={`Search or user@host:port  ${pretty(settings?.keybindings["palette"] ?? ACTIONS.palette.keys)}`} value={q} className="pl-7.5"
        onFocus={() => setOpen(true)} onBlur={() => setTimeout(() => setOpen(false), 120)}
        onChange={(e) => { setQ(e.target.value); setIndex(0); setOpen(true); }}
        onKeyDown={(e) => {
          if (e.key === "ArrowDown") { e.preventDefault(); setIndex((i) => Math.min(i + 1, options.length - 1)); }
          else if (e.key === "ArrowUp") { e.preventDefault(); setIndex((i) => Math.max(i - 1, 0)); }
          else if (e.key === "Enter") pick(index);
          else if (e.key === "Escape") e.currentTarget.blur();
        }} />
      {open && options.length > 0 && (
        <ul id="connection-options" role="listbox" className="absolute inset-x-0 top-8 z-30 rounded-md border bg-panel p-1 shadow-xl">
          {options.map((o, i) => (
            <li key={o.key} id={`opt-${i}`} role="option" aria-selected={i === index} onMouseEnter={() => setIndex(i)} onMouseDown={(e) => { e.preventDefault(); pick(i); }}
              className={cn("flex h-7 items-center gap-2 rounded-sm px-2", i === index && "bg-raised")}>
              {o.key === "quick" ? <Zap className="size-3.5 text-accent-text" /> : <StateDot session={sessions[o.key]} />}
              <span className="truncate">{o.label}</span><span className="ml-auto truncate text-xs text-muted">{o.detail}</span>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

export function TopBar() {
  const { sessions, view, serverId, set } = useApp();
  return (
    <header className="flex h-10 shrink-0 items-center gap-3 border-b bg-panel px-3">
      <span className="font-mono text-sm font-bold tracking-tight"><span className="text-accent-text">&gt;_</span> BakuSSH</span>
      <ConnectionSearch />
      <div role="tablist" aria-label="Open servers" className="flex min-w-0 flex-1 items-center gap-1 overflow-x-auto">
        {Object.values(sessions).map((s) => {
          const active = view === "server" && serverId === s.id;
          return (
            <div key={s.id} className={cn("group flex h-7 max-w-48 shrink-0 items-center rounded-md border border-transparent hover:bg-raised", active && "border-line bg-raised")}>
              <button type="button" role="tab" aria-selected={active} onClick={() => openServer(s.id, active ? undefined : "overview")} className="flex min-w-0 items-center gap-2 py-1 pl-2">
                <StateDot session={s} /><span className="truncate">{s.name}</span>
              </button>
              <IconButton label={`Close ${s.name}`} size="iconSm" onClick={() => void closeSession(s.id)}><X /></IconButton>
            </div>
          );
        })}
      </div>
      <Button onClick={() => { set({ view: "terminals" }); openTab(null); }}><SquareTerminal />Local terminal</Button>
    </header>
  );
}

export function StatusBar() {
  const { sessions, serverId, transfers, tunnels, set } = useApp();
  const s = serverId ? sessions[serverId] : undefined;
  const running = Object.values(transfers).filter((t) => t.status === "running");
  const queued = Object.values(transfers).filter((t) => t.status === "queued").length;
  const active = Object.values(tunnels).filter((t) => t.status === "active").length;
  const connected = Object.values(sessions).filter(isConnected).length;
  const total = running.reduce((n, t) => n + t.bytesTotal, 0);
  const done = running.reduce((n, t) => n + t.bytesDone, 0);
  return (
    <footer className="flex h-6 shrink-0 items-center gap-4 border-t bg-panel px-3 text-xs text-muted">
      {s ? (
        <>
          <span className="flex items-center gap-1.5 text-fg"><StateDot session={s} />{s.username}@{s.host}</span>
          <span>{stateLabel(s)}{s.state.status === "reconnecting" && ` (attempt ${s.state.attempt})`}</span>
          {isConnected(s) && s.latencyMs !== null && <span title="Round trip time of an SSH ping">{s.latencyMs} ms</span>}
        </>
      ) : <span>No server selected</span>}
      <span className="ml-auto">{connected} connected</span>
      <button type="button" className="hover:text-fg" onClick={() => set({ view: "transfers" })}>
        {running.length ? `${running.length} transferring${total ? ` · ${Math.min(100, Math.round((done / total) * 100))}%` : ""}` : "No transfers"}{queued ? ` · ${queued} queued` : ""}
      </button>
      <button type="button" className="hover:text-fg" onClick={() => set({ view: "tunnels" })}>{active === 1 ? "1 tunnel" : `${active} tunnels`}</button>
    </footer>
  );
}
