import { Channel, invoke } from "@tauri-apps/api/core";
import type * as T from "./types";

/** Every backend failure arrives as `{ kind, message }`. */
export class AppError extends Error {
  constructor(readonly kind: T.ErrorKind, message: string) {
    super(message);
    this.name = "AppError";
  }
  static from(e: unknown): AppError {
    if (e instanceof AppError) return e;
    if (typeof e === "object" && e !== null && "kind" in e && "message" in e) {
      return new AppError(e.kind as T.ErrorKind, String(e.message));
    }
    return new AppError("internal", e instanceof Error ? e.message : String(e));
  }
}

async function call<R = void>(cmd: string, args?: Record<string, unknown>): Promise<R> {
  try {
    return await invoke<R>(cmd, args);
  } catch (e) {
    throw AppError.from(e);
  }
}

type Id = string;
type Endpoint = string | null;

export const api = {
  appInfo: () => call<T.AppInfo>("app_info"),
  settings: () => call<T.Settings>("settings_get"),
  saveSettings: (settings: T.Settings) => call<T.Settings>("settings_set", { settings }),
  layout: (key: string) => call<string | null>("layout_get", { key }),
  saveLayout: (key: string, layout: string) => call("layout_set", { key, layout }),
  exportConfig: (includeConnections: boolean) => call<boolean>("config_export", { includeConnections }),
  importConfig: (path: string) => call<string>("config_import", { path }),

  connections: () => call<T.Connection[]>("conn_list"),
  saveConnection: (connection: T.Connection) => call<T.Connection>("conn_save", { connection }),
  duplicateConnection: (id: Id) => call<T.Connection>("conn_duplicate", { id }),
  deleteConnection: (id: Id) => call("conn_delete", { id }),
  forgetCredentials: (id: Id) => call("credentials_forget", { id }),
  groups: () => call<T.Group[]>("group_list"),
  saveGroup: (group: T.Group) => call<T.Group>("group_save", { group }),
  deleteGroup: (id: Id) => call("group_delete", { id }),
  history: () => call<T.HistoryEntry[]>("history_list"),
  clearHistory: () => call("history_clear"),
  readSshConfig: (path: string | null) => call<T.ImportResult>("ssh_config_read", { path }),
  importSshConfig: (path: string | null, aliases: string[]) => call<number>("ssh_config_import", { path, aliases }),
  knownHosts: () => call<T.KnownHost[]>("known_hosts_list"),
  removeKnownHost: (host: string) => call("known_hosts_remove", { host }),

  connect: (id: Id) => call<T.Session>("session_connect", { id }),
  quickConnect: (connection: T.Connection) => call<T.Session>("session_quick", { connection }),
  reconnect: (id: Id) => call<T.Session>("session_reconnect", { id }),
  disconnect: (id: Id) => call("session_disconnect", { id }),
  forgetSession: (id: Id) => call("session_forget", { id }),
  sessions: () => call<T.Session[]>("session_list"),
  answerPrompt: (id: Id, reply: { decision?: "reject" | "once" | "always"; value?: string; save?: boolean }) =>
    call("prompt_answer", { id, reply }),

  openTerminal: (session: Endpoint, cols: number, rows: number, onData: (d: Uint8Array) => void) => {
    const output = new Channel<ArrayBuffer>((d) => onData(new Uint8Array(d)));
    return call<Id>("term_open", { session, cols, rows, output });
  },
  writeTerminal: (id: Id, data: string) => call("term_write", { id, data }),
  resizeTerminal: (id: Id, cols: number, rows: number) => call("term_resize", { id, cols, rows }),
  ackTerminal: (id: Id, bytes: number) => call("term_ack", { id, bytes }),
  closeTerminal: (id: Id) => call("term_close", { id }),

  list: (session: Endpoint, path: string | null) => call<T.Listing>("fs_list", { session, path }),
  create: (session: Endpoint, dir: string, name: string, folder: boolean) => call("fs_create", { session, dir, name, folder }),
  rename: (session: Endpoint, path: string, name: string) => call("fs_rename", { session, path, name }),
  remove: (session: Endpoint, paths: string[]) => call<number>("fs_delete", { session, paths, confirmed: true }),
  chmod: (session: Endpoint, paths: string[], mode: number) => call("fs_chmod", { session, paths, mode }),
  relocate: (session: Endpoint, paths: string[], dir: string, copy: boolean) => call("fs_relocate", { session, paths, dir, copy }),
  search: (session: Endpoint, path: string, query: string) =>
    call<{ entries: T.Entry[]; truncated: boolean }>("fs_search", { session, path, query }),
  cancelSearch: () => call("fs_search_cancel"),
  readFile: (session: Endpoint, path: string, full: boolean) => call<T.FileContent>("fs_read", { session, path, full }),
  writeFile: (session: Endpoint, path: string, text: string, expected: { mtime: number | null; size: number }, force: boolean) =>
    call<T.Entry>("fs_write", { session, path, text, expectedMtime: expected.mtime, expectedSize: expected.size, force }),
  openExternal: (session: Id, path: string) => call<Id>("edit_open", { session, path }),
  uploadExternal: (id: Id, force: boolean) => call("edit_upload", { id, force }),
  externalEdits: () => call<T.ExternalEdit[]>("edit_list"),
  closeExternal: (id: Id) => call("edit_close", { id }),

  transferConflicts: (specs: T.TransferSpec[]) => call<string[]>("xfer_conflicts", { specs }),
  transfer: (specs: T.TransferSpec[]) => call<Id[]>("xfer_enqueue", { specs }),
  transfers: () => call<T.Transfer[]>("xfer_list"),
  cancelTransfer: (id: Id) => call("xfer_cancel", { id }),
  retryTransfer: (id: Id) => call("xfer_retry", { id }),
  clearTransfers: () => call<T.Transfer[]>("xfer_clear"),
  transferHistory: () => call<T.TransferRecord[]>("xfer_history"),
  clearTransferHistory: () => call("xfer_history_clear"),

  syncProfiles: () => call<T.SyncProfile[]>("sync_profiles"),
  saveSyncProfile: (profile: T.SyncProfile) => call<T.SyncProfile>("sync_profile_save", { profile }),
  deleteSyncProfile: (id: Id) => call("sync_profile_delete", { id }),
  compare: (task: Id, session: Id, local: string, remote: string, options: T.SyncOptions) =>
    call<T.SyncPlan>("sync_compare", { task, session, local, remote, options }),
  runSync: (plan: Id, resolutions: Record<string, T.Resolution>, confirmDeletes: boolean) =>
    call<T.SyncReport>("sync_execute", { plan, resolutions, confirmDeletes }),
  cancelSync: (id: Id) => call("sync_cancel", { id }),

  startMonitor: (session: Id) => call<T.Sample[]>("monitor_start", { session }),
  stopMonitor: (session: Id) => call("monitor_stop", { session }),
  storedMetrics: (connection: Id, hours: number) => call<T.Sample[]>("monitor_stored", { connection, hours }),
  processes: (session: Id) => call<T.Process[]>("proc_list", { session }),
  signal: (session: Id, pid: number, signal: string, elevate: boolean) => call("proc_signal", { session, pid, signal, elevate }),
  services: (session: Id) => call<T.Service[]>("svc_list", { session }),
  serviceDetails: (session: Id, unit: string) => call<Record<string, string>>("svc_details", { session, unit }),
  serviceAction: (session: Id, unit: string, action: string, elevate: boolean) => call("svc_action", { session, unit, action, elevate }),
  engines: (session: Id, elevate: boolean) => call<T.EngineInfo[]>("ctr_detect", { session, elevate }),
  containers: (session: Id, engine: T.Engine, elevate: boolean) => call<T.Container[]>("ctr_list", { session, engine, elevate }),
  containerResources: (session: Id, engine: T.Engine, kind: string, elevate: boolean) =>
    call<Record<string, string>[]>("ctr_resources", { session, engine, kind, elevate }),
  inspectContainer: (session: Id, engine: T.Engine, id: Id, elevate: boolean) => call<unknown>("ctr_inspect", { session, engine, id, elevate }),
  containerAction: (session: Id, engine: T.Engine, id: Id, action: string, elevate: boolean) =>
    call("ctr_action", { session, engine, id, action, elevate }),
  pm2: (session: Id) => call<T.Pm2App[]>("pm2_list", { session }),
  pm2Action: (session: Id, id: number, action: string) => call("pm2_action", { session, id, action }),

  startLog: (session: Id, source: T.LogSource, lines: number, elevate: boolean) => call<Id>("log_start", { session, source, lines, elevate }),
  pauseLog: (id: Id, paused: boolean) => call("log_pause", { id, paused }),
  stopLog: (id: Id) => call("log_stop", { id }),
  saveLog: (name: string, text: string) => call<boolean>("log_save", { name, text }),

  snippets: () => call<T.Snippet[]>("snippet_list"),
  saveSnippet: (snippet: T.Snippet) => call<T.Snippet>("snippet_save", { snippet }),
  deleteSnippet: (id: Id) => call("snippet_delete", { id }),
  runSnippet: (sessions: Id[], command: string) => call<T.RunResult[]>("snippet_run", { sessions, command, confirmed: true }),
  tunnels: () => call<T.Tunnel[]>("tunnel_list"),
  saveTunnel: (tunnel: T.Tunnel) => call<T.Tunnel>("tunnel_save", { tunnel }),
  deleteTunnel: (id: Id) => call("tunnel_delete", { id }),
  tunnelStates: () => call<T.TunnelState[]>("tunnel_states"),
  startTunnel: (id: Id) => call("tunnel_start", { id }),
  stopTunnel: (id: Id) => call("tunnel_stop", { id }),
  checkPort: (host: string, port: number) => call("port_check", { host, port }),
};
