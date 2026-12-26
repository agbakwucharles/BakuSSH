import type { Connection, Entry, Process, Sample, Session, Settings } from "@/lib/types";
import { blankConnection } from "@/lib/utils";
import { useApp } from "@/store/app";
import { emit } from "@tauri-apps/api/event";
import { mockIPC } from "@tauri-apps/api/mocks";
import { act } from "@testing-library/react";

export const settings: Settings = {
  theme: "dark", terminalFontFamily: "monospace", terminalFontSize: 13, terminalTheme: "bakussh", terminalScrollback: 1000, terminalCursorBlink: false, copyOnSelect: false,
  defaultShell: "", defaultPort: 22, defaultUsername: "", connectTimeoutSecs: 15, keepaliveSecs: 30, reconnectAttempts: 5, idleTimeoutMins: 0, monitorIntervalSecs: 5,
  monitorStore: false, monitorRetentionDays: 7, alertsEnabled: false, alertCpu: 90, alertMemory: 90, alertDisk: 90, transferConcurrency: 3, transferExclusions: [],
  showHidden: false, notifications: false, saveCredentials: true, logLevel: "info", externalEditor: "", keybindings: {},
};
export const connection = (p: Partial<Connection> = {}): Connection => ({ ...blankConnection(22, "deploy"), id: "c1", name: "web-1", host: "10.0.0.5", ...p });
export const session = (p: Partial<Session> = {}): Session => ({ id: "c1", name: "web-1", host: "10.0.0.5", port: 22, username: "deploy", saved: true, state: { status: "connected" }, latencyMs: 12, ...p });
export const entry = (name: string, p: Partial<Entry> = {}): Entry => ({ name, path: `/srv/${name}`, kind: "file", size: 100, mtime: 1_700_000_000, mode: 0o644, uid: 0, gid: 0, owner: "root", group: "root", linkTarget: null, targetIsDir: false, ...p });
export const proc = (p: Partial<Process> = {}): Process => ({ pid: 4242, ppid: 1, user: "deploy", state: "S", cpu: 1.5, memory: 2, rss: 1024, elapsed: "01:00", command: "node server.js", ...p });
export const sample = (p: Partial<Sample> = {}): Sample => ({ ts: 1_700_000_000, hostname: "web-1", os: "Debian 12", system: "Linux", kernel: "6.1", arch: "x86_64", cores: 4, cpu: 20, memory: { total: 100, used: 40 }, swap: { total: 0, used: 0 }, disks: [], load: [1, 1, 1], uptime: 100, processes: 90, temperature: null, netRx: 10, netTx: 5, ...p });

type Handler = (args: Record<string, unknown>) => unknown;
/** Stands in for the Rust side of the bridge and records every call. */
export function backend(handlers: Record<string, unknown> = {}) {
  const calls: { cmd: string; args: Record<string, unknown> }[] = [];
  mockIPC((cmd, payload) => {
    const args = (payload ?? {}) as Record<string, unknown>;
    calls.push({ cmd, args });
    const h = handlers[cmd];
    return typeof h === "function" ? (h as Handler)(args) : (h ?? null);
  }, { shouldMockEvents: true });
  const initial = useApp.getInitialState();
  useApp.setState({ ...initial, ready: true, settings, info: { version: "0.1.0", platform: "linux", dataDir: "/data", logDir: "/logs", username: "me" } }, true);
  return { calls, named: (cmd: string) => calls.filter((c) => c.cmd === cmd).map((c) => c.args) };
}
export const send = (event: string, payload: unknown) => act(async () => { await emit(event, payload); });
