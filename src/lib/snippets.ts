import type { Snippet } from "./types";

export interface Variable { name: string; fallback: string }

/** Finds `{{name}}` and `{{name:default}}`. */
export function variables(command: string): Variable[] {
  const found = new Map<string, string>();
  for (const m of command.matchAll(/\{\{\s*([A-Za-z_]\w*)\s*(?::([^}]*))?\}\}/g)) {
    const name = m[1] ?? "";
    if (!found.has(name) || !found.get(name)) found.set(name, m[2] ?? "");
  }
  return [...found].map(([name, fallback]) => ({ name, fallback }));
}

export function shellQuote(v: string): string {
  return /^[\w@%+=:,./-]+$/.test(v) ? v : `'${v.replaceAll("'", `'\\''`)}'`;
}

/** Values are quoted, so a variable can only ever be one argument. */
export function fill(command: string, values: Record<string, string>): string {
  return command.replace(/\{\{\s*([A-Za-z_]\w*)\s*(?::([^}]*))?\}\}/g, (_, name: string, fallback?: string) =>
    shellQuote(values[name] || fallback || ""),
  );
}

const DANGER: [RegExp, string][] = [
  [/\brm\s+(-\w*\s+)*-?\w*[rf]/, "deletes files"],
  [/\b(mkfs(\.\w+)?|wipefs|fdisk|parted|sgdisk)\b/, "changes disks"],
  [/\bdd\b.*\bof=/, "overwrites a device or file"],
  [/\b(shutdown|reboot|poweroff|halt)\b|\binit\s+[06]\b/, "stops or restarts the server"],
  [/\b(drop|truncate)\s+(table|database|schema)\b/i, "deletes database content"],
  [/\bprune\b|\b(docker|podman)\s+(volume\s+)?rm\b/, "removes container data"],
  [/\bgit\s+(reset\s+--hard|clean\s+-\w*f|push\s+.*--force)/, "discards Git changes"],
  [/\b(systemctl|service)\s+.*\b(stop|disable|mask)\b/, "stops a service"],
  [/\bkill(all)?\b|\bpkill\b/, "ends processes"],
  [/\bchmod\s+-R\b|\bchown\s+-R\b/, "changes many permissions"],
  [/>\s*\/dev\/(sd|nvme|vd)/, "overwrites a disk"],
  [/\biptables\s+-F|\bufw\s+(disable|reset)/, "changes the firewall"],
];

/** Reasons to warn. This is a reminder for the reader, not a security boundary. */
export function dangers(command: string): string[] {
  return DANGER.filter(([re]) => re.test(command)).map(([, why]) => why);
}

const s = (category: string, name: string, command: string, description = ""): Snippet => ({ id: "", category, name, command, description, favorite: false });

export const STARTERS: Snippet[] = [
  s("Linux administration", "Largest folders", "du -xhd1 {{path:/var}} 2>/dev/null | sort -rh | head -20", "Biggest folders below a path"),
  s("Linux administration", "Recent logins", "last -n 20"),
  s("Linux administration", "Memory by process", "ps -eo pid,user,rss,args --sort=-rss | head -15"),
  s("Networking", "Listening ports", "ss -tulpn"),
  s("Networking", "Check a TCP port", "timeout 5 bash -c 'exec 3<>/dev/tcp/$0/$1 && echo open' {{host}} {{port:443}}"),
  s("Networking", "Addresses and routes", "ip -br addr; ip route"),
  s("Docker", "Disk usage", "docker system df -v"),
  s("Docker", "Recent container logs", "docker logs --tail 200 {{container}}"),
  s("Podman", "Running pods", "podman pod ps"),
  s("Podman", "Container health", "podman ps --format '{{.Names}} {{.Status}}'"),
  s("PM2", "Application details", "pm2 describe {{app}}"),
  s("PM2", "Save the process list", "pm2 save"),
  s("PostgreSQL", "Database sizes", "psql -d {{database:postgres}} -c 'select datname, pg_size_pretty(pg_database_size(datname)) from pg_database order by pg_database_size(datname) desc'"),
  s("PostgreSQL", "Long running queries", "psql -d {{database:postgres}} -c \"select pid, now()-query_start as age, state, left(query,80) from pg_stat_activity where state <> 'idle' order by age desc nulls last limit 20\""),
  s("Systemd", "Failed units", "systemctl --failed --no-pager"),
  s("Systemd", "Slowest boot steps", "systemd-analyze blame --no-pager | head -20"),
  s("Git", "Status of a repository", "git -C {{path}} status -sb"),
  s("Git", "Recent commits", "git -C {{path}} log --oneline -20"),
];
