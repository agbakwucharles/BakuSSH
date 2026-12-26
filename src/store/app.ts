import { api, AppError } from "@/lib/ipc";
import type * as T from "@/lib/types";
import { omit } from "@/lib/utils";
import { listen } from "@tauri-apps/api/event";
import { isPermissionGranted, requestPermission, sendNotification } from "@tauri-apps/plugin-notification";
import { create } from "zustand";

export type View = "dashboard" | "connections" | "terminals" | "files" | "transfers" | "snippets" | "tunnels" | "settings" | "server";
export type ServerTab = "overview" | "terminal" | "files" | "processes" | "services" | "containers" | "pm2" | "logs";
export interface Toast { id: number; level: "info" | "success" | "warning" | "error"; message: string; action?: { label: string; run: () => void } }
export interface ConfirmRequest {
  title: string;
  body?: string;
  items?: string[];
  confirm?: string;
  danger?: boolean;
  /** Ask for a line of text; the promise then resolves to it. */
  input?: { label: string; value?: string; placeholder?: string };
  resolve: (v: string | null) => void;
}

interface State {
  ready: boolean;
  info: T.AppInfo | null;
  settings: T.Settings | null;
  connections: T.Connection[];
  groups: T.Group[];
  sessions: Record<string, T.Session>;
  transfers: Record<string, T.Transfer>;
  tunnels: Record<string, T.TunnelState>;
  prompts: T.Prompt[];
  toasts: Toast[];
  confirm: ConfirmRequest | null;
  view: View;
  serverId: string | null;
  serverTab: ServerTab;
  sidebar: boolean;
  /** A log source chosen elsewhere, picked up by the log explorer. */
  logRequest: T.LogSource | null;
  set: (p: Partial<State>) => void;
}

export const useApp = create<State>((set) => ({
  ready: false, info: null, settings: null, connections: [], groups: [], sessions: {}, transfers: {}, tunnels: {}, prompts: [],
  toasts: [], confirm: null, view: "dashboard", serverId: null, serverTab: "overview", sidebar: true, logRequest: null,
  set: (p) => set(p),
}));
const { getState: get, setState: set } = useApp;

let toastId = 0;
export function toast(level: Toast["level"], message: string, action?: Toast["action"]) {
  const id = ++toastId;
  set((s) => ({ toasts: [...s.toasts.slice(-4), { id, level, message, action }] }));
  // Errors and anything with a button stay until dismissed.
  if (level !== "error" && !action) setTimeout(() => dismiss(id), 5000);
}
export const dismiss = (id: number) => set((s) => ({ toasts: s.toasts.filter((t) => t.id !== id) }));

/** Report a failure. A cancelled action is the user's own choice, so it stays silent. */
export function fail(e: unknown) {
  const err = AppError.from(e);
  if (err.kind !== "cancelled") toast("error", err.message);
}

export const askText = (r: Omit<ConfirmRequest, "resolve">) =>
  new Promise<string | null>((resolve) => {
    // Only one question is open at a time; a newer one answers the older with "cancel".
    get().confirm?.resolve(null);
    set({ confirm: { ...r, resolve } });
  });
export const confirm = async (r: Omit<ConfirmRequest, "resolve" | "input">) => (await askText(r)) !== null;

/** Try without privileges first and only offer sudo when the server asks for it. */
export async function withPrivilege<R>(what: string, run: (elevate: boolean) => Promise<R>): Promise<R> {
  try {
    return await run(false);
  } catch (e) {
    const err = AppError.from(e);
    if (err.kind !== "privilege_required") throw err;
    const ok = await confirm({ title: "Administrator access needed", body: `${what} was refused:\n${err.message}\n\nTry again with sudo?`, confirm: "Use sudo" });
    if (!ok) throw new AppError("cancelled", "Cancelled");
    return run(true);
  }
}

export const reloadConnections = async () => {
  const [connections, groups] = await Promise.all([api.connections(), api.groups()]);
  set({ connections, groups });
};

export async function saveSettings(patch: Partial<T.Settings>) {
  const current = get().settings;
  if (!current) return;
  try {
    set({ settings: await api.saveSettings({ ...current, ...patch }) });
  } catch (e) {
    fail(e);
  }
}

export function openServer(id: string, tab: ServerTab = "overview") {
  set({ view: "server", serverId: id, serverTab: tab });
}

export async function connect(id: string, tab?: ServerTab) {
  try {
    const s = await api.connect(id);
    set((st) => ({ sessions: { ...st.sessions, [s.id]: s } }));
    openServer(s.id, tab);
  } catch (e) {
    fail(e);
  }
}

export async function quickConnect(c: T.Connection) {
  try {
    const s = await api.quickConnect(c);
    set((st) => ({ sessions: { ...st.sessions, [s.id]: s } }));
    openServer(s.id);
  } catch (e) {
    fail(e);
  }
}

export async function closeSession(id: string) {
  const prefix = `${get().sessions[id]?.name ?? ""}:`;
  const running = Object.values(get().transfers).some((t) => t.status === "running" && (t.source.startsWith(prefix) || t.destination.startsWith(prefix)));
  if (running && !(await confirm({ title: "Transfers are running", body: "Closing this server stops its transfers.", confirm: "Close server", danger: true }))) return;
  await api.forgetSession(id).catch(fail);
}

export const isConnected = (s: T.Session | undefined) => s?.state.status === "connected";

export async function uploadExternal(id: string, path: string, force = false): Promise<void> {
  try {
    await api.uploadExternal(id, force);
    toast("success", `Uploaded ${path}`);
  } catch (e) {
    const err = AppError.from(e);
    if (err.kind !== "conflict") fail(e);
    else if (await confirm({ title: "Replace the newer version?", body: err.message, confirm: "Replace", danger: true })) await uploadExternal(id, path, true);
  }
}

async function notify(title: string, body: string) {
  if (!get().settings?.notifications || document.hasFocus()) return;
  try {
    if ((await isPermissionGranted()) || (await requestPermission()) === "granted") sendNotification({ title, body });
  } catch {
    // The in-app message is already visible; a missing system notification is not an error.
  }
}

export async function start() {
  const on = <P>(name: string, fn: (p: P) => void) => listen<P>(name, (e) => fn(e.payload));
  const stops = await Promise.all([
    on<T.Session>("session-state", (s) => set((st) => ({ sessions: { ...st.sessions, [s.id]: s } }))),
    on<{ id: string }>("session-removed", ({ id }) =>
      set((st) => {
        const sessions = omit(st.sessions, id);
        const here = st.view === "server" && st.serverId === id;
        return { sessions, ...(here ? { view: "connections" as const, serverId: null } : {}) };
      })),
    on<{ id: string; latencyMs: number }>("session-latency", ({ id, latencyMs }) =>
      set((st) => {
        const s = st.sessions[id];
        return s ? { sessions: { ...st.sessions, [id]: { ...s, latencyMs } } } : {};
      })),
    on<T.Prompt>("prompt", (p) => set((st) => ({ prompts: [...st.prompts, p] }))),
    on<{ id: string }>("prompt-closed", ({ id }) => set((st) => ({ prompts: st.prompts.filter((p) => p.id !== id) }))),
    on<{ level: Toast["level"]; message: string }>("notice", (n) => toast(n.level, n.message)),
    on<T.Transfer>("transfer", (t) => {
      const before = get().transfers[t.id]?.status;
      set((st) => ({ transfers: { ...st.transfers, [t.id]: t } }));
      if (before === "running" && t.status === "failed") {
        toast("error", `Transfer failed: ${t.error ?? t.source}`);
        void notify("Transfer failed", t.source);
      } else if (before === "running" && t.status === "done") void notify("Transfer finished", t.source);
    }),
    on<T.TunnelState>("tunnel-state", (t) => {
      set((st) => ({ tunnels: { ...st.tunnels, [t.id]: t } }));
      if (t.status === "error" && t.error) toast("warning", `Tunnel stopped: ${t.error}`);
    }),
    on<{ message: string }>("monitor-alert", ({ message }) => {
      toast("warning", message);
      void notify("Resource alert", message);
    }),
    on<{ id: string; path: string }>("external-edit-changed", ({ id, path }) =>
      toast("info", `${path} was saved in your editor.`, { label: "Upload", run: () => void uploadExternal(id, path) })),
  ]);
  const [info, settings, connections, groups, sessions, transfers, tunnels] = await Promise.all([
    api.appInfo(), api.settings(), api.connections(), api.groups(), api.sessions(), api.transfers(), api.tunnelStates(),
  ]);
  const map = <V extends { id: string }>(l: V[]) => Object.fromEntries(l.map((v) => [v.id, v]));
  set({ ready: true, info, settings, connections, groups, sessions: map(sessions), transfers: map(transfers), tunnels: map(tunnels) });
  return () => stops.forEach((s) => s());
}
