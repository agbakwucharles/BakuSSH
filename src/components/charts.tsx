import type { Sample } from "@/lib/types";
import { bytes, clock, cn, percent, ratio } from "@/lib/utils";
import { CircleAlert, CircleCheck, CircleHelp, TriangleAlert } from "lucide-react";
import { Area, AreaChart, CartesianGrid, ResponsiveContainer, Tooltip, XAxis, YAxis } from "recharts";

export interface Line { key: string; label: string; color: string; value: (s: Sample) => number | null }

export const CPU: Line = { key: "cpu", label: "CPU", color: "var(--series-1)", value: (s) => s.cpu };
export const MEMORY: Line = { key: "memory", label: "Memory", color: "var(--series-1)", value: (s) => ratio(s.memory) };
export const NETWORK: Line[] = [
  { key: "rx", label: "Received", color: "var(--series-1)", value: (s) => s.netRx },
  { key: "tx", label: "Sent", color: "var(--series-2)", value: (s) => s.netTx },
];

/** One measure per chart and one axis. Missing readings leave a gap instead of dropping to zero. */
export function Chart({ title, samples, lines, unit, height = 150 }: { title: string; samples: Sample[]; lines: Line[]; unit: "percent" | "bytes"; height?: number }) {
  const data = samples.map((s) => ({ ts: s.ts, ...Object.fromEntries(lines.map((l) => [l.key, l.value(s)])) }));
  const last = samples.at(-1);
  const show = (v: number | null | undefined) => (unit === "percent" ? percent(v, 1) : v === null || v === undefined ? "–" : `${bytes(v)}/s`);
  const known = data.some((d) => lines.some((l) => typeof (d as Record<string, unknown>)[l.key] === "number"));
  return (
    <figure className="min-w-0 rounded-md border bg-panel p-3">
      <figcaption className="mb-2 flex items-baseline gap-4">
        <span className="font-medium">{title}</span>
        {lines.map((l) => (
          <span key={l.key} className="flex items-center gap-1.5 text-xs text-muted">
            {lines.length > 1 && <><span className="h-0.5 w-3" style={{ background: l.color }} />{l.label}</>}
            <span className="font-medium tabular-nums text-fg">{last ? show(l.value(last)) : "–"}</span>
          </span>
        ))}
      </figcaption>
      <div style={{ height }}>
        {known ? (
          <ResponsiveContainer width="100%" height="100%">
            <AreaChart data={data} margin={{ top: 4, right: 4, bottom: 0, left: 0 }}>
              <CartesianGrid vertical={false} stroke="var(--line)" />
              <XAxis dataKey="ts" type="number" domain={["dataMin", "dataMax"]} tickFormatter={clock} minTickGap={70} stroke="var(--line)" tick={{ fill: "var(--muted)", fontSize: 11 }} tickLine={false} />
              <YAxis width={58} domain={unit === "percent" ? [0, 100] : [0, "auto"]} ticks={unit === "percent" ? [0, 50, 100] : undefined} tickCount={3} tickFormatter={(v: number) => (unit === "percent" ? `${v}%` : bytes(v))} stroke="none" tick={{ fill: "var(--muted)", fontSize: 11 }} />
              <Tooltip isAnimationActive={false} cursor={{ stroke: "var(--muted)", strokeWidth: 1 }} content={({ active, payload, label }) => active && payload?.length ? (
                <div className="rounded-md border bg-panel px-2 py-1.5 text-xs shadow-xl">
                  <p className="mb-1 text-muted">{clock(Number(label))}</p>
                  {lines.map((l) => {
                    const v = payload.find((p) => p.dataKey === l.key)?.value;
                    return <p key={l.key} className="flex items-center gap-2"><span className="h-0.5 w-3" style={{ background: l.color }} />{l.label}<span className="ml-auto pl-3 font-medium tabular-nums">{show(typeof v === "number" ? v : null)}</span></p>;
                  })}
                </div>
              ) : null} />
              {lines.map((l) => <Area key={l.key} dataKey={l.key} name={l.label} type="linear" stroke={l.color} strokeWidth={2} fill={l.color} fillOpacity={lines.length > 1 ? 0 : 0.12} dot={false} activeDot={{ r: 4, stroke: "var(--panel)", strokeWidth: 2 }} isAnimationActive={false} connectNulls={false} />)}
            </AreaChart>
          </ResponsiveContainer>
        ) : <p className="grid h-full place-items-center text-xs text-muted">{samples.length > 1 ? "This server does not report this metric" : "Collecting the first readings…"}</p>}
      </div>
    </figure>
  );
}

export type Health = "good" | "warn" | "bad" | "unknown";
/** Critical at the alert limit, a warning within 15 points of it. */
export function level(value: number | null, limit: number): Health {
  if (value === null) return "unknown";
  return value >= limit ? "bad" : value >= limit - 15 ? "warn" : "good";
}
/** "Good" needs CPU and memory readings; a problem in any known reading is still reported. */
export function health(s: Sample | undefined, limits: { alertCpu: number; alertMemory: number; alertDisk: number }): Health {
  if (!s) return "unknown";
  const disk = s.disks?.length ? Math.max(...s.disks.map((d) => ratio({ total: d.used + d.available, used: d.used }) ?? 0)) : null;
  const all = [level(s.cpu, limits.alertCpu), level(ratio(s.memory), limits.alertMemory), level(disk, limits.alertDisk)];
  return all.includes("bad") ? "bad" : all.includes("warn") ? "warn" : all[0] === "unknown" || all[1] === "unknown" ? "unknown" : "good";
}
const HEALTH = {
  good: { icon: CircleCheck, label: "Healthy", tone: "text-good" }, warn: { icon: TriangleAlert, label: "Needs attention", tone: "text-warn" },
  bad: { icon: CircleAlert, label: "Critical", tone: "text-bad" }, unknown: { icon: CircleHelp, label: "Not measured", tone: "text-muted" },
};
export function HealthBadge({ value }: { value: Health }) {
  const { icon: Icon, label, tone } = HEALTH[value];
  return <span className="inline-flex items-center gap-1.5 text-xs"><Icon className={cn("size-3.5", tone)} />{label}</span>;
}

export function Meter({ label, value, detail, limit }: { label: string; value: number | null; detail?: string; limit: number }) {
  const l = level(value, limit);
  return (
    <div className="min-w-0">
      <p className="flex items-baseline justify-between gap-2"><span className="truncate text-xs text-muted">{label}</span><span className="font-medium tabular-nums">{value === null ? "Unavailable" : percent(value)}</span></p>
      <div role="meter" aria-label={label} aria-valuemin={0} aria-valuemax={100} aria-valuenow={value ?? undefined} aria-valuetext={value === null ? "Unavailable" : percent(value)} className="my-1 h-1.5 overflow-hidden rounded-full bg-raised">
        {value !== null && <div className={cn("h-full transition-[width]", { good: "bg-[var(--series-1)]", warn: "bg-warn", bad: "bg-bad", unknown: "" }[l])} style={{ width: `${Math.min(100, value)}%` }} />}
      </div>
      {detail && <p className="truncate text-xs text-muted" title={detail}>{detail}</p>}
    </div>
  );
}
