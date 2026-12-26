import { Empty, ErrorState, PageTitle, Spinner, Tabs, Toolbar, useLoad } from "@/components/common";
import { Button, IconButton } from "@/components/ui/button";
import { api } from "@/lib/ipc";
import type { Transfer } from "@/lib/types";
import { bytes, cn, date, duration } from "@/lib/utils";
import { fail, useApp } from "@/store/app";
import { ArrowLeftRight, Download, History, RotateCw, Upload, X } from "lucide-react";
import { useState } from "react";
import { Sync } from "./sync";

const ICON = { upload: Upload, download: Download, relay: ArrowLeftRight, local: ArrowLeftRight };
const STATUS = { queued: "Queued", running: "Transferring", done: "Finished", failed: "Failed", cancelled: "Cancelled" };

function Row({ t }: { t: Transfer }) {
  const Icon = ICON[t.kind];
  const pct = t.status === "done" ? 100 : t.bytesTotal ? Math.min(100, (t.bytesDone / t.bytesTotal) * 100) : 0;
  const running = t.status === "running";
  return (
    <li className="flex items-center gap-3 border-b border-line/60 px-3 py-2">
      <Icon className="size-4 shrink-0 text-muted" />
      <div className="min-w-0 flex-1">
        <p className="flex gap-2"><span className="truncate font-medium">{t.source}</span><span className="shrink-0 text-muted">to</span><span className="truncate text-muted">{t.destination}</span></p>
        <div role="progressbar" aria-label={`Progress of ${t.source}`} aria-valuenow={Math.round(pct)} aria-valuemin={0} aria-valuemax={100} className="my-1 h-1 overflow-hidden rounded-full bg-raised">
          <div className={cn("h-full transition-[width]", t.status === "failed" ? "bg-bad" : t.status === "done" ? "bg-good" : "bg-accent")} style={{ width: `${pct}%` }} />
        </div>
        <p className="flex gap-3 text-xs text-muted">
          <span className={cn(t.status === "failed" && "text-bad")}>{STATUS[t.status]}</span>
          <span className="tabular-nums">{bytes(t.bytesDone)} of {bytes(t.bytesTotal)}</span>
          {t.filesTotal > 1 && <span className="tabular-nums">{t.filesDone} of {t.filesTotal} files</span>}
          {t.skipped > 0 && <span>{t.skipped} skipped</span>}
          {running && <span className="tabular-nums">{bytes(t.speed)}/s</span>}
          {running && t.etaSecs !== null && <span>{duration(t.etaSecs)} left</span>}
          <span className="selectable min-w-0 truncate" title={t.error ?? t.current}>{t.error ?? t.current}</span>
        </p>
      </div>
      {(running || t.status === "queued") && <IconButton label="Cancel transfer" onClick={() => void api.cancelTransfer(t.id).catch(fail)}><X /></IconButton>}
      {(t.status === "failed" || t.status === "cancelled") && <Button size="sm" title={t.status === "failed" ? "Continues from where it stopped when possible" : undefined} onClick={() => void api.retryTransfer(t.id).catch(fail)}><RotateCw />Retry</Button>}
    </li>
  );
}

function PastTransfers() {
  const { data, error, reload } = useLoad(api.transferHistory);
  if (error) return <ErrorState error={error} retry={() => void reload()} />;
  if (!data) return <Spinner />;
  if (!data.length) return <Empty icon={History} title="No past transfers" />;
  return (
    <div className="h-full overflow-auto">
      <div className="flex justify-end p-2"><Button size="sm" onClick={() => void api.clearTransferHistory().then(reload, fail)}>Clear history</Button></div>
      <table className="w-full table-fixed"><tbody>
        {data.map((t) => (
          <tr key={t.id} className="border-t border-line/60">
            <td className="w-44 px-3 py-1 text-muted">{date(t.finishedAt)}</td><td className="truncate px-3" title={t.source}>{t.source}</td><td className="truncate px-3 text-muted" title={t.destination}>{t.destination}</td>
            <td className="w-24 px-3 text-right tabular-nums">{bytes(t.bytes)}</td><td className={cn("w-28 px-3 capitalize", t.status === "failed" && "text-bad")} title={t.error ?? undefined}>{t.status}</td>
          </tr>
        ))}
      </tbody></table>
    </div>
  );
}

export function Transfers() {
  const transfers = useApp((s) => s.transfers);
  const [tab, setTab] = useState<"queue" | "history" | "sync">("queue");
  const list = Object.values(transfers).sort((a, b) => b.order - a.order);
  const clear = () => api.clearTransfers().then((l) => useApp.setState({ transfers: Object.fromEntries(l.map((t) => [t.id, t])) }), fail);
  return (
    <div className="flex h-full flex-col">
      <Toolbar>
        <PageTitle>Transfers</PageTitle>
        <Tabs label="Transfer views" value={tab} onChange={setTab} tabs={[{ id: "queue", label: "Queue", count: list.length }, { id: "history", label: "History" }, { id: "sync", label: "Synchronize" }]} />
        {tab === "queue" && <Button className="ml-auto" disabled={!list.some((t) => t.status !== "running" && t.status !== "queued")} onClick={() => void clear()}>Clear finished</Button>}
      </Toolbar>
      <div className="min-h-0 flex-1 overflow-auto">
        {tab === "history" ? <PastTransfers /> : tab === "sync" ? <Sync /> : list.length ? <ul>{list.map((t) => <Row key={t.id} t={t} />)}</ul>
          : <Empty icon={ArrowLeftRight} title="No transfers">Drag files between the two panes of the File Explorer to start one.</Empty>}
      </div>
    </div>
  );
}
