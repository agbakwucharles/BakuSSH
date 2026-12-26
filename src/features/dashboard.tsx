import { HealthBadge, Meter, health } from "@/components/charts";
import { Empty, PageTitle, StateDot, stateLabel, Toolbar } from "@/components/common";
import { Button } from "@/components/ui/button";
import type { Session } from "@/lib/types";
import { ago, bytes, duration, ratio } from "@/lib/utils";
import { connect, isConnected, openServer, useApp } from "@/store/app";
import { useMonitor } from "@/store/monitor";
import { Server } from "lucide-react";

function ServerCard({ session }: { session: Session }) {
  const settings = useApp((s) => s.settings);
  const { samples, error } = useMonitor(session.id);
  const s = samples.at(-1);
  if (!settings) return null;
  const root = s?.disks?.find((d) => d.mount === "/") ?? s?.disks?.[0];
  const up = isConnected(session);
  return (
    <button type="button" onClick={() => openServer(session.id)} className="flex min-w-0 flex-col gap-3 rounded-md border bg-panel p-3 text-left transition-colors hover:border-muted">
      <span className="flex w-full items-center gap-2"><StateDot session={session} /><span className="truncate font-medium">{session.name}</span><span className="ml-auto">{up ? <HealthBadge value={health(s, settings)} /> : <span className="text-xs text-muted">{stateLabel(session)}</span>}</span></span>
      {up ? (
        <>
          <span className="grid w-full grid-cols-3 gap-4">
            <Meter label="CPU" value={s?.cpu ?? null} limit={settings.alertCpu} detail={s?.cores ? `${s.cores} cores` : undefined} />
            <Meter label="Memory" value={ratio(s?.memory)} limit={settings.alertMemory} detail={s?.memory ? `${bytes(s.memory.used)} of ${bytes(s.memory.total)}` : undefined} />
            <Meter label={root ? `Disk ${root.mount}` : "Disk"} value={root ? ratio({ total: root.used + root.available, used: root.used }) : null} limit={settings.alertDisk} detail={root ? `${bytes(root.available)} free` : undefined} />
          </span>
          <span className="flex w-full gap-4 truncate text-xs text-muted">{error ? <span className="truncate text-warn">{error}</span> : <><span className="truncate">{s?.os ?? "Reading system information…"}</span><span className="ml-auto shrink-0">{s?.load ? `Load ${s.load[0].toFixed(2)}` : ""}</span><span className="shrink-0">{s?.uptime ? `Up ${duration(s.uptime)}` : ""}</span></>}</span>
        </>
      ) : <span className="line-clamp-2 text-xs text-muted">{session.state.status === "failed" ? session.state.error.message : `${session.username}@${session.host}`}</span>}
    </button>
  );
}

export function Dashboard() {
  const { sessions, connections, set } = useApp();
  const open = Object.values(sessions);
  const recent = connections.filter((c) => !isConnected(sessions[c.id]) && (c.favorite || c.lastConnectedAt)).sort((a, b) => Number(b.favorite) - Number(a.favorite) || (b.lastConnectedAt ?? 0) - (a.lastConnectedAt ?? 0)).slice(0, 10);
  return (
    <div className="flex h-full flex-col">
      <Toolbar><PageTitle>Dashboard</PageTitle><span className="text-xs text-muted">{open.filter(isConnected).length} of {connections.length} saved servers connected</span></Toolbar>
      <div className="min-h-0 flex-1 space-y-5 overflow-auto p-3">
        {open.length ? <section aria-label="Open servers" className="grid grid-cols-[repeat(auto-fill,minmax(24rem,1fr))] gap-3">{open.map((s) => <ServerCard key={s.id} session={s} />)}</section>
          : !recent.length && <Empty icon={Server} title="Connect to your first server" action={<Button variant="primary" onClick={() => set({ view: "connections" })}>Go to connections</Button>}>Live CPU, memory and disk usage of every open server appears here. Nothing is installed on your servers.</Empty>}
        {recent.length > 0 && (
          <section>
            <h2 className="mb-1.5 text-xs font-medium text-muted">Favorites and recent</h2>
            <ul className="divide-y divide-line/60 rounded-md border bg-panel">
              {recent.map((c) => <li key={c.id} className="flex items-center gap-3 px-3 py-1.5"><span className="font-medium">{c.name}</span><span className="truncate font-mono text-xs text-muted">{c.username}@{c.host}</span><span className="ml-auto text-xs text-muted">{ago(c.lastConnectedAt)}</span><Button size="sm" onClick={() => void connect(c.id)}>Connect</Button></li>)}
            </ul>
          </section>
        )}
      </div>
    </div>
  );
}
