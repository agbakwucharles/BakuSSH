export type AuthType = "password" | "key" | "agent";

export interface Connection {
  id: string;
  name: string;
  host: string;
  port: number;
  username: string;
  authType: AuthType;
  keyPath: string | null;
  groupId: string | null;
  favorite: boolean;
  jumpId: string | null;
  keepaliveSecs: number | null;
  timeoutSecs: number | null;
  autoReconnect: boolean;
  notes: string;
  lastConnectedAt: number | null;
}
export interface Group { id: string; name: string; parentId: string | null }
export interface HistoryEntry { id: number; connectionId: string | null; label: string; startedAt: number; outcome: string; detail: string }

export type SessionState =
  | { status: "connecting" }
  | { status: "connected" }
  | { status: "reconnecting"; attempt: number; error: string }
  | { status: "disconnected" }
  | { status: "failed"; error: { kind: ErrorKind; message: string } };
export interface Session {
  id: string;
  name: string;
  host: string;
  port: number;
  username: string;
  saved: boolean;
  state: SessionState;
  latencyMs: number | null;
}

export type ErrorKind =
  | "validation" | "not_found" | "conflict" | "auth" | "host_key" | "network" | "timeout" | "permission"
  | "privilege_required" | "unsupported" | "cancelled" | "database" | "credentials" | "io" | "remote" | "internal";

export interface Settings {
  theme: "dark" | "light" | "system";
  terminalFontFamily: string;
  terminalFontSize: number;
  terminalTheme: string;
  terminalScrollback: number;
  terminalCursorBlink: boolean;
  copyOnSelect: boolean;
  defaultShell: string;
  defaultPort: number;
  defaultUsername: string;
  connectTimeoutSecs: number;
  keepaliveSecs: number;
  reconnectAttempts: number;
  idleTimeoutMins: number;
  monitorIntervalSecs: number;
  monitorStore: boolean;
  monitorRetentionDays: number;
  alertsEnabled: boolean;
  alertCpu: number;
  alertMemory: number;
  alertDisk: number;
  transferConcurrency: number;
  transferExclusions: string[];
  showHidden: boolean;
  notifications: boolean;
  saveCredentials: boolean;
  logLevel: "error" | "warn" | "info" | "debug";
  externalEditor: string;
  keybindings: Record<string, string>;
}
export interface AppInfo { version: string; platform: string; dataDir: string; logDir: string; username: string }

export interface Entry {
  name: string;
  path: string;
  kind: "file" | "dir" | "symlink" | "other";
  size: number;
  mtime: number | null;
  mode: number | null;
  uid: number | null;
  gid: number | null;
  owner: string | null;
  group: string | null;
  linkTarget: string | null;
  targetIsDir: boolean;
}
export interface Listing { path: string; entries: Entry[] }
export interface FileContent { kind: "text" | "image" | "binary"; text: string | null; dataUrl: string | null; truncated: boolean; size: number; mtime: number | null }

export type Policy = "fail" | "overwrite" | "skip" | "rename";
export interface TransferSpec { srcSession: string | null; srcPath: string; dstSession: string | null; dstDir: string; policy: Policy }
export interface Transfer {
  id: string;
  order: number;
  kind: "upload" | "download" | "relay" | "local";
  source: string;
  destination: string;
  dstSession: string | null;
  dstDir: string;
  status: "queued" | "running" | "done" | "failed" | "cancelled";
  error: string | null;
  current: string;
  bytesDone: number;
  bytesTotal: number;
  filesDone: number;
  filesTotal: number;
  skipped: number;
  speed: number;
  etaSecs: number | null;
}
export interface TransferRecord { id: string; kind: string; source: string; destination: string; bytes: number; files: number; status: string; error: string | null; startedAt: number; finishedAt: number }

export interface SyncOptions { direction: "upload" | "download" | "both"; checksum: boolean; delete: boolean; exclude: string[] }
export interface SyncProfile { id: string; name: string; connectionId: string; localPath: string; remotePath: string; options: SyncOptions }
export type SyncAction = "upload" | "download" | "delete_local" | "delete_remote" | "conflict" | "blocked";
export interface SyncItem { rel: string; isDir: boolean; action: SyncAction; reason: string; size: number }
export interface SyncPlan { id: string; localPath: string; remotePath: string; items: SyncItem[]; unchanged: number; ignoredLinks: number; extra: number; deleteEnabled: boolean }
export interface SyncReport { uploaded: number; downloaded: number; deleted: number; skipped: number; bytes: number; failures: { rel: string; error: string }[]; durationMs: number; cancelled: boolean }
export type Resolution = "keep_local" | "keep_remote" | "skip";

export interface Usage { total: number; used: number }
export interface Disk { filesystem: string; fsType: string | null; mount: string; total: number; used: number; available: number }
export interface Sample {
  ts: number;
  hostname: string | null;
  os: string | null;
  system: string | null;
  kernel: string | null;
  arch: string | null;
  cores: number | null;
  cpu: number | null;
  memory: Usage | null;
  swap: Usage | null;
  disks: Disk[] | null;
  load: [number, number, number] | null;
  uptime: number | null;
  processes: number | null;
  temperature: number | null;
  netRx: number | null;
  netTx: number | null;
}
export interface Process { pid: number; ppid: number; user: string; state: string; cpu: number | null; memory: number | null; rss: number | null; elapsed: string; command: string }
export interface Service { unit: string; load: string; active: string; sub: string; enabled: string | null; description: string }
export type Engine = "docker" | "podman";
export interface EngineInfo { engine: Engine; version: string | null; error: string | null }
export interface Container { id: string; name: string; image: string; state: string; status: string; ports: string; project: string | null; service: string | null; composeFile: string | null }
export interface Pm2App { id: number; name: string; status: string; pid: number | null; cpu: number | null; memory: number | null; startedAt: number | null; restarts: number | null; mode: string; version: string | null; script: string | null }

export type LogSource =
  | { type: "journal"; unit: string | null; priority: number | null }
  | { type: "file"; path: string }
  | { type: "container"; engine: Engine; id: string }
  | { type: "pm2"; id: number };
export interface LogLine { ts: number | null; level: "error" | "warning" | "info" | "debug" | null; source: string | null; text: string }

export interface Snippet { id: string; name: string; category: string; command: string; description: string; favorite: boolean }
export interface RunResult { sessionId: string; code: number | null; stdout: string; stderr: string; truncated: boolean; error: string | null }
export type TunnelKind = "local" | "remote" | "dynamic";
export interface Tunnel { id: string; name: string; connectionId: string; kind: TunnelKind; bindHost: string; bindPort: number; targetHost: string; targetPort: number }
export interface TunnelState { id: string; status: "active" | "waiting" | "error" | "stopped"; error: string | null; connections: number }
export interface KnownHost { host: string; keyType: string; fingerprint: string }
export interface ImportResult { hosts: { alias: string; connection: Connection; jump: string | null }[]; warnings: string[] }

export type Prompt =
  | { id: string; type: "host_key"; prompt: { host: string; port: number; keyType: string; fingerprint: string; otherTypes: string[] } }
  | { id: string; type: "secret"; prompt: { kind: "password" | "passphrase" | "interactive" | "sudo"; title: string; message: string; echo: boolean; canSave: boolean } };

/** A remote file open in a program outside BakuSSH. */
export interface ExternalEdit { id: string; session: string; path: string }
