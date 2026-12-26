import { clsx, type ClassValue } from "clsx";
import { twMerge } from "tailwind-merge";
import type { AuthType, Connection, Entry } from "./types";

export const cn = (...c: ClassValue[]) => twMerge(clsx(c));

const UNITS = ["B", "KB", "MB", "GB", "TB", "PB"];
export function bytes(n: number | null | undefined): string {
  if (n === null || n === undefined) return "–";
  let v = n;
  let u = 0;
  while (v >= 1024 && u < UNITS.length - 1) {
    v /= 1024;
    u++;
  }
  return `${u === 0 || v >= 100 ? Math.round(v) : v.toFixed(1)} ${UNITS[u]}`;
}

/** Unavailable values are shown as a dash, never as zero. */
export const percent = (n: number | null | undefined, digits = 0) => (n === null || n === undefined ? "–" : `${n.toFixed(digits)}%`);
export const ratio = (u: { total: number; used: number } | null | undefined) => (u && u.total > 0 ? (u.used / u.total) * 100 : null);

export function duration(secs: number | null | undefined): string {
  if (secs === null || secs === undefined) return "–";
  const s = Math.floor(secs);
  const d = Math.floor(s / 86400);
  const h = Math.floor((s % 86400) / 3600);
  const m = Math.floor((s % 3600) / 60);
  if (d) return `${d}d ${h}h`;
  if (h) return `${h}h ${m}m`;
  if (m) return `${m}m ${s % 60}s`;
  return `${s}s`;
}

const stamp = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });
export const date = (secs: number | null | undefined) => (secs ? stamp.format(secs * 1000) : "–");
export const clock = (secs: number) => new Date(secs * 1000).toLocaleTimeString();

export function ago(secs: number | null): string {
  if (!secs) return "Never";
  const s = Math.max(0, Date.now() / 1000 - secs);
  return s < 60 ? "Just now" : `${duration(s).split(" ")[0]} ago`;
}

export function modeString(e: Entry): string {
  if (e.mode === null) return "–";
  const kind = { dir: "d", symlink: "l", file: "-", other: "?" }[e.kind];
  const m = e.mode;
  const bits = [6, 3, 0].map((s) => ((m >> s) & 4 ? "r" : "-") + ((m >> s) & 2 ? "w" : "-") + ((m >> s) & 1 ? "x" : "-"));
  return kind + bits.join("");
}

export type SortKey = "name" | "size" | "mtime" | "type";
export const isFolder = (e: Entry) => e.kind === "dir" || (e.kind === "symlink" && e.targetIsDir);
const ext = (n: string) => (n.lastIndexOf(".") > 0 ? n.slice(n.lastIndexOf(".") + 1).toLowerCase() : "");

/** Folders first, then the chosen column, with the name as tie-breaker. */
export function sortEntries(list: Entry[], key: SortKey, desc: boolean): Entry[] {
  const byName = (a: Entry, b: Entry) => a.name.localeCompare(b.name, undefined, { numeric: true, sensitivity: "base" });
  const by: Record<SortKey, (a: Entry, b: Entry) => number> = {
    name: byName,
    size: (a, b) => a.size - b.size,
    mtime: (a, b) => (a.mtime ?? 0) - (b.mtime ?? 0),
    type: (a, b) => ext(a.name).localeCompare(ext(b.name)),
  };
  return [...list].sort((a, b) => {
    const f = Number(isFolder(b)) - Number(isFolder(a));
    if (f) return f;
    return (by[key](a, b) || byName(a, b)) * (desc ? -1 : 1);
  });
}

export function crumbs(path: string): { label: string; path: string }[] {
  const windows = /^[A-Za-z]:/.test(path) || path.startsWith("\\\\");
  const sep = windows ? "\\" : "/";
  const parts = path.split(sep).filter(Boolean);
  const out = windows ? [] : [{ label: "/", path: "/" }];
  let acc = "";
  for (const p of parts) {
    acc = windows ? (acc ? `${acc.replace(/\\$/, "")}\\${p}` : `${p}\\`) : `${acc}/${p}`;
    out.push({ label: p, path: acc });
  }
  return out;
}

export function blankConnection(port = 22, username = "", authType: AuthType = "password"): Connection {
  return {
    id: "", name: "", host: "", port, username, authType, keyPath: null, groupId: null, favorite: false, jumpId: null,
    keepaliveSecs: null, timeoutSecs: null, autoReconnect: true, notes: "", lastConnectedAt: null,
  };
}

/** Parses `user@host:port`, with IPv6 as `user@[::1]:22` or a bare `::1`. */
export function parseTarget(text: string, port: number, user: string): Connection | null {
  const t = text.trim().replace(/^ssh\s+/, "").replace(/^ssh:\/\//, "");
  const at = t.lastIndexOf("@");
  const username = at >= 0 ? t.slice(0, at) : user;
  const rest = t.slice(at + 1);
  const bracket = /^\[([^\]]+)\](?::(\d+))?$/.exec(rest);
  const plain = /^([^:\s]+)(?::(\d+))?$/.exec(rest);
  const m = bracket ?? plain ?? (/^[0-9a-f:]+$/i.test(rest) && rest.includes("::") ? [rest, rest, undefined] : null);
  const host = m?.[1];
  const p = m?.[2] ? Number(m[2]) : port;
  if (!host || !username || p < 1 || p > 65535 || !/^[\w.:%-]+$/.test(host)) return null;
  return { ...blankConnection(p, username), host, name: `${username}@${host}` };
}

/** A copy of a record without one key. */
export const omit = <T,>(record: Record<string, T>, key: string): Record<string, T> => Object.fromEntries(Object.entries(record).filter(([k]) => k !== key));
