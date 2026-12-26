import { AppError } from "@/lib/ipc";
import type { Session, SessionState } from "@/lib/types";
import { cn } from "@/lib/utils";
import { useVirtualizer } from "@tanstack/react-virtual";
import { ArrowDown, ArrowUp, CircleAlert, LoaderCircle, RefreshCw, Search } from "lucide-react";
import { useCallback, useEffect, useRef, useState, type ComponentType, type ReactNode } from "react";
import { Button } from "./ui/button";
import { Input } from "./ui/form";

export const Spinner = ({ label = "Loading…" }: { label?: string }) => (
  <div role="status" className="flex h-full min-h-24 items-center justify-center gap-2 text-muted"><LoaderCircle className="size-4 animate-spin" />{label}</div>
);

export function Empty({ icon: Icon, title, children, action }: { icon: ComponentType<{ className?: string }>; title: string; children?: ReactNode; action?: ReactNode }) {
  return (
    <div className="flex h-full min-h-40 flex-col items-center justify-center gap-2 p-6 text-center">
      <Icon className="size-6 text-muted" />
      <p className="font-medium">{title}</p>
      {children && <p className="max-w-md text-muted">{children}</p>}
      {action && <div className="mt-1 flex gap-2">{action}</div>}
    </div>
  );
}

export function ErrorState({ error, retry }: { error: AppError; retry?: () => void }) {
  const unsupported = error.kind === "unsupported";
  return (
    <div role="alert" className="flex h-full min-h-40 flex-col items-center justify-center gap-2 p-6 text-center">
      <CircleAlert className={cn("size-6", unsupported ? "text-muted" : "text-bad")} />
      <p className="font-medium">{unsupported ? "Not available on this server" : "This could not be loaded"}</p>
      <p className="selectable max-w-lg whitespace-pre-wrap break-words text-muted">{error.message}</p>
      {retry && <Button onClick={retry}><RefreshCw />Try again</Button>}
    </div>
  );
}

/** Loads data, keeps the previous result while refreshing, and ignores outdated answers. */
export function useLoad<R>(load: () => Promise<R>, intervalMs = 0) {
  const [state, setState] = useState<{ data?: R; error?: AppError; loading: boolean }>({ loading: true });
  const run = useRef(0);
  const reload = useCallback(async () => {
    const mine = ++run.current;
    setState((s) => ({ ...s, loading: true }));
    try {
      const data = await load();
      if (mine === run.current) setState({ data, loading: false });
    } catch (e) {
      if (mine === run.current) setState((s) => ({ data: s.data, error: AppError.from(e), loading: false }));
    }
  }, [load]);
  useEffect(() => {
    let timer: ReturnType<typeof setTimeout> | undefined;
    let live = true;
    // The next refresh is scheduled after the last one ends, so slow servers are never flooded.
    const loop = async () => {
      if (!document.hidden) await reload();
      if (live && intervalMs) timer = setTimeout(() => void loop(), intervalMs);
    };
    void loop();
    return () => {
      live = false;
      // eslint-disable-next-line react-hooks/exhaustive-deps -- a counter, not a DOM node: the newest value is wanted
      run.current++;
      clearTimeout(timer);
    };
  }, [reload, intervalMs]);
  return { ...state, reload };
}

const STATES: Record<SessionState["status"], { label: string; dot: string }> = {
  connected: { label: "Connected", dot: "bg-good" },
  connecting: { label: "Connecting", dot: "bg-warn animate-pulse" },
  reconnecting: { label: "Reconnecting", dot: "bg-warn animate-pulse" },
  disconnected: { label: "Disconnected", dot: "bg-muted" },
  failed: { label: "Failed", dot: "bg-bad" },
};
export const stateLabel = (s: Session | undefined) => STATES[s?.state.status ?? "disconnected"].label;
export const StateDot = ({ session }: { session: Session | undefined }) => (
  <span role="img" aria-label={stateLabel(session)} title={stateLabel(session)} className={cn("size-2 shrink-0 rounded-full", STATES[session?.state.status ?? "disconnected"].dot)} />
);

type Tone = "good" | "warn" | "bad" | "muted";
export const Badge = ({ tone, children }: { tone: Tone; children: ReactNode }) => (
  <span className="inline-flex items-center gap-1.5 whitespace-nowrap text-xs">
    <span className={cn("size-1.5 rounded-full", { good: "bg-good", warn: "bg-warn", bad: "bg-bad", muted: "bg-muted" }[tone])} />{children}
  </span>
);

export function Toolbar({ children, className }: { children: ReactNode; className?: string }) {
  return <div className={cn("flex h-10 shrink-0 items-center gap-2 border-b bg-panel px-3", className)}>{children}</div>;
}
export const PageTitle = ({ children }: { children: ReactNode }) => <h1 className="mr-2 text-sm font-semibold">{children}</h1>;

export function SearchInput({ value, onChange, placeholder, className }: { value: string; onChange: (v: string) => void; placeholder: string; className?: string }) {
  return (
    <div className={cn("relative w-56", className)}>
      <Search className="pointer-events-none absolute left-2 top-1.5 size-4 text-muted" />
      <Input type="search" aria-label={placeholder} placeholder={placeholder} value={value} onChange={(e) => onChange(e.target.value)} className="pl-7.5" />
    </div>
  );
}

export function Tabs<K extends string>({ tabs, value, onChange, label }: { tabs: { id: K; label: string; count?: number }[]; value: K; onChange: (k: K) => void; label: string }) {
  return (
    <div role="tablist" aria-label={label} className="flex h-full items-stretch gap-0.5">
      {tabs.map((t) => (
        <button key={t.id} role="tab" type="button" aria-selected={value === t.id} onClick={() => onChange(t.id)}
          className={cn("border-b-2 border-transparent px-2.5 text-muted transition-colors hover:text-fg", value === t.id && "border-accent font-medium text-fg")}>
          {t.label}{t.count !== undefined && <span className="ml-1.5 text-xs text-muted">{t.count}</span>}
        </button>
      ))}
    </div>
  );
}

export interface Column<R> {
  id: string;
  label: string;
  /** Tailwind grid track, for example `minmax(0,1fr)`. */
  width: string;
  cell: (r: R) => ReactNode;
  sort?: (r: R) => string | number | null;
  align?: "right";
}

/** A sortable table that only draws visible rows. Missing values always sort last. */
export function Table<R>({ rows, columns, rowKey, onOpen, selected, onSelect, initialSort, label }: {
  rows: R[]; columns: Column<R>[]; rowKey: (r: R) => string; onOpen?: (r: R) => void; selected?: string | null; onSelect?: (r: R) => void;
  initialSort?: { id: string; desc: boolean }; label: string;
}) {
  const [sort, setSort] = useState(initialSort ?? null);
  const scroller = useRef<HTMLDivElement>(null);
  const by = columns.find((c) => c.id === sort?.id)?.sort;
  const sorted = by && sort ? [...rows].sort((a, b) => {
    const [x, y] = [by(a), by(b)];
    if (x === null || y === null) return Number(x === null) - Number(y === null);
    const d = typeof x === "number" && typeof y === "number" ? x - y : String(x).localeCompare(String(y), undefined, { numeric: true });
    return sort.desc ? -d : d;
  }) : rows;
  const virtual = useVirtualizer({ count: sorted.length, getScrollElement: () => scroller.current, estimateSize: () => 28, overscan: 12 });
  const grid = { gridTemplateColumns: columns.map((c) => c.width).join(" ") };
  return (
    <div role="table" aria-label={label} aria-rowcount={rows.length} className="flex h-full min-h-0 flex-col">
      <div ref={scroller} className="min-h-0 flex-1 overflow-auto">
      <div role="row" style={grid} className="sticky top-0 z-10 grid h-7 items-center gap-3 border-b bg-panel px-3 text-xs text-muted">
        {columns.map((c) => (
          <div key={c.id} role="columnheader" aria-sort={sort?.id === c.id ? (sort.desc ? "descending" : "ascending") : undefined} className={cn("truncate", c.align === "right" && "text-right")}>
            {c.sort ? (
              <button type="button" className="inline-flex items-center gap-1 hover:text-fg" onClick={() => setSort({ id: c.id, desc: sort?.id === c.id ? !sort.desc : c.align === "right" })}>
                {c.label}{sort?.id === c.id && (sort.desc ? <ArrowDown className="size-3" /> : <ArrowUp className="size-3" />)}
              </button>
            ) : c.label}
          </div>
        ))}
      </div>
        <div style={{ height: virtual.getTotalSize(), position: "relative" }}>
          {virtual.getVirtualItems().map((v) => {
            const r = sorted[v.index];
            if (!r) return null;
            const key = rowKey(r);
            return (
              <div key={key} role="row" aria-selected={selected === key} tabIndex={onSelect || onOpen ? 0 : undefined}
                onClick={() => onSelect?.(r)} onDoubleClick={() => onOpen?.(r)}
                onKeyDown={(e) => e.key === "Enter" && e.target === e.currentTarget && (onOpen ?? onSelect)?.(r)}
                style={{ ...grid, position: "absolute", top: 0, left: 0, right: 0, height: 28, transform: `translateY(${v.start}px)` }}
                className={cn("grid items-center gap-3 border-b border-line/50 px-3 hover:bg-raised/60", selected === key && "bg-raised")}>
                {columns.map((c) => <div key={c.id} role="cell" className={cn("min-w-0 truncate", c.align === "right" && "text-right tabular-nums")}>{c.cell(r)}</div>)}
              </div>
            );
          })}
        </div>
      </div>
    </div>
  );
}
