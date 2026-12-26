import { api, AppError } from "@/lib/ipc";
import { omit } from "@/lib/utils";
import { terminalTheme } from "@/lib/themes";
import { bindings, chord, isMac } from "@/lib/keys";
import { listen } from "@tauri-apps/api/event";
import { readText, writeText } from "@tauri-apps/plugin-clipboard-manager";
import { FitAddon } from "@xterm/addon-fit";
import { SearchAddon } from "@xterm/addon-search";
import { Unicode11Addon } from "@xterm/addon-unicode11";
import { Terminal } from "@xterm/xterm";
import { create } from "zustand";
import { fail, isConnected, useApp } from "./app";

export type Leaf = { type: "leaf"; id: string; session: string | null };
export type Split = { type: "split"; id: string; dir: "horizontal" | "vertical"; children: [Node, Node]; sizes: [number, number] };
export type Node = Leaf | Split;
export interface Tab { id: string; root: Node; active: string }
export type PaneStatus = { status: "idle" | "opening" | "open" } | { status: "ended"; reason: string };

interface State {
  tabs: Tab[];
  current: string | null;
  panes: Record<string, PaneStatus>;
  finding: boolean;
}
export const useTerms = create<State>(() => ({ tabs: [], current: null, panes: {}, finding: false }));
const { getState: get, setState: set } = useTerms;

const uid = () => crypto.randomUUID();
export const leaves = (n: Node): Leaf[] => (n.type === "leaf" ? [n] : [...leaves(n.children[0]), ...leaves(n.children[1])]);

export function replaceNode(n: Node, id: string, make: (n: Node) => Node | null): Node | null {
  if (n.id === id) return make(n);
  if (n.type === "leaf") return n;
  const a = replaceNode(n.children[0], id, make);
  const b = replaceNode(n.children[1], id, make);
  if (!a || !b) return a ?? b;
  return a === n.children[0] && b === n.children[1] ? n : { ...n, children: [a, b] };
}

/** Lives outside React so switching views never loses a terminal's content. */
class Pane {
  readonly term: Terminal;
  readonly fit = new FitAddon();
  readonly search = new SearchAddon();
  readonly element = document.createElement("div");
  backend: string | null = null;
  private opened = false;
  private queue = "";
  private sending = false;
  private unacked = 0;

  constructor(readonly id: string, readonly session: string | null) {
    const s = useApp.getState().settings;
    this.element.className = "h-full w-full";
    this.term = new Terminal({
      allowProposedApi: true,
      fontFamily: s?.terminalFontFamily,
      fontSize: s?.terminalFontSize,
      scrollback: s?.terminalScrollback,
      cursorBlink: s?.terminalCursorBlink,
      theme: terminalTheme(s?.terminalTheme ?? "baku"),
      macOptionIsMeta: false,
      rightClickSelectsWord: false,
    });
    this.term.loadAddon(this.fit);
    this.term.loadAddon(this.search);
    this.term.loadAddon(new Unicode11Addon());
    this.term.unicode.activeVersion = "11";
    this.term.onData((d) => this.send(d));
    this.term.onBinary((d) => this.send(d));
    this.term.onResize(({ cols, rows }) => {
      if (this.backend) void api.resizeTerminal(this.backend, cols, rows).catch(() => undefined);
    });
    this.term.onSelectionChange(() => {
      if (useApp.getState().settings?.copyOnSelect) this.copy();
    });
    this.term.attachCustomKeyEventHandler((e) => this.key(e));
  }

  /** Returns false for keys the app handles instead of the shell. */
  private key(e: KeyboardEvent): boolean {
    if (e.type !== "keydown") return true;
    if (!isMac && e.ctrlKey && e.shiftKey && (e.code === "KeyC" || e.code === "KeyV")) {
      e.preventDefault();
      if (e.code === "KeyC") this.copy();
      else void this.paste();
      return false;
    }
    const c = chord(e);
    return !(c && bindings(useApp.getState().settings?.keybindings ?? {}).has(c));
  }

  copy() {
    const text = this.term.getSelection();
    if (text) void writeText(text).catch(fail);
  }
  async paste() {
    try {
      this.term.paste(await readText());
    } catch {
      // The clipboard is empty or holds something other than text.
    }
  }

  /** One write at a time, so fast typing and long pastes always arrive in order. */
  send(data: string) {
    this.queue += data;
    if (!this.sending) void this.flush();
  }
  private async flush() {
    this.sending = true;
    while (this.queue && this.backend) {
      const chunk = this.queue.slice(0, 32_768);
      this.queue = this.queue.slice(chunk.length);
      try {
        await api.writeTerminal(this.backend, chunk);
      } catch {
        break;
      }
    }
    this.queue = "";
    this.sending = false;
  }

  attach(parent: HTMLElement) {
    parent.appendChild(this.element);
    if (!this.opened) {
      this.opened = true;
      this.term.open(this.element);
    }
    this.resize();
  }
  resize() {
    if (this.element.clientWidth > 40 && this.element.clientHeight > 20) this.fit.fit();
  }

  async start() {
    if (get().panes[this.id]?.status === "opening" || this.backend) return;
    setStatus(this.id, { status: "opening" });
    try {
      if (this.session && !isConnected(useApp.getState().sessions[this.session])) await waitConnected(this.session);
      this.resize();
      const output = (d: Uint8Array) => {
        this.term.write(d, () => {
          this.unacked += d.length;
          if (this.backend && this.unacked > 65_536) {
            void api.ackTerminal(this.backend, this.unacked);
            this.unacked = 0;
          }
        });
      };
      this.unacked = 0;
      const { cols, rows } = this.term;
      const backend = await api.openTerminal(this.session, cols, rows, output);
      const early = ended.get(backend);
      if (early !== undefined) {
        ended.delete(backend);
        setStatus(this.id, { status: "ended", reason: early });
        return;
      }
      if (!panes.has(this.id)) {
        void api.closeTerminal(backend);
        return;
      }
      this.backend = backend;
      setStatus(this.id, { status: "open" });
      // The pane may have been laid out while the shell was starting.
      if (this.term.cols !== cols || this.term.rows !== rows) void api.resizeTerminal(backend, this.term.cols, this.term.rows).catch(() => undefined);
      this.term.focus();
    } catch (e) {
      setStatus(this.id, { status: "ended", reason: AppError.from(e).message });
    }
  }

  dispose() {
    if (this.backend) void api.closeTerminal(this.backend);
    this.backend = null;
    this.element.remove();
    this.term.dispose();
  }
}

async function waitConnected(id: string) {
  const known = useApp.getState().sessions[id];
  await (known ? api.reconnect(id) : api.connect(id));
  await new Promise<void>((done, bad) => {
    const check = () => {
      const st = useApp.getState().sessions[id]?.state;
      if (st?.status === "connected") done();
      else if (st?.status === "failed") bad(new AppError(st.error.kind, st.error.message));
      else if (st?.status === "disconnected") bad(new AppError("cancelled", "Not connected"));
      else return false;
      return true;
    };
    if (check()) return;
    const stop = useApp.subscribe(() => check() && stop());
  });
}

const panes = new Map<string, Pane>();
/** Exits that arrive before `term_open` has returned the id they belong to. */
const ended = new Map<string, string>();
const setStatus = (id: string, s: PaneStatus) => set((st) => ({ panes: { ...st.panes, [id]: s } }));

void listen<{ id: string; code: number | null; reason: string }>("terminal-exit", ({ payload: p }) => {
  const reason = p.code ? `${p.reason} (exit code ${p.code})` : p.reason;
  const pane = [...panes.values()].find((x) => x.backend === p.id);
  if (!pane) {
    ended.set(p.id, reason);
    setTimeout(() => ended.delete(p.id), 5000);
    return;
  }
  pane.backend = null;
  setStatus(pane.id, { status: "ended", reason });
});

export function pane(leaf: Leaf): Pane {
  let p = panes.get(leaf.id);
  if (!p) {
    p = new Pane(leaf.id, leaf.session);
    panes.set(leaf.id, p);
  }
  return p;
}

function save() {
  // Quick connections cannot be reopened later, so only saved servers and local shells are kept.
  const known = new Set(useApp.getState().connections.map((c) => c.id));
  const tabs = get().tabs.filter((t) => leaves(t.root).every((l) => l.session === null || known.has(l.session)));
  void api.saveLayout("terminals", JSON.stringify({ tabs, current: get().current })).catch(() => undefined);
}

function update(tabs: Tab[], extra: Partial<State> = {}) {
  set({ tabs, ...extra });
  save();
}

export function openTab(session: string | null) {
  const leaf: Leaf = { type: "leaf", id: uid(), session };
  const tab: Tab = { id: uid(), root: leaf, active: leaf.id };
  update([...get().tabs, tab], { current: tab.id });
  void pane(leaf).start();
}

export function split(dir: Split["dir"]) {
  const tab = get().tabs.find((t) => t.id === get().current);
  const from = tab && leaves(tab.root).find((l) => l.id === tab.active);
  if (!tab || !from) return;
  const leaf: Leaf = { type: "leaf", id: uid(), session: from.session };
  const root = replaceNode(tab.root, from.id, (n) => ({ type: "split", id: uid(), dir, children: [n, leaf], sizes: [50, 50] }));
  if (!root) return;
  update(get().tabs.map((t) => (t.id === tab.id ? { ...t, root, active: leaf.id } : t)));
  void pane(leaf).start();
}

export function closePane(id: string) {
  panes.get(id)?.dispose();
  panes.delete(id);
  const tabs = get().tabs.flatMap((t) => {
    const root = replaceNode(t.root, id, () => null);
    if (!root) return [];
    return [{ ...t, root, active: t.active === id ? (leaves(root)[0]?.id ?? "") : t.active }];
  });
  const current = tabs.some((t) => t.id === get().current) ? get().current : (tabs.at(-1)?.id ?? null);
  update(tabs, { current, panes: omit(get().panes, id) });
}
export const closeTab = (id: string) => {
  const tab = get().tabs.find((t) => t.id === id);
  if (tab) leaves(tab.root).forEach((l) => closePane(l.id));
};
export const closeActivePane = () => {
  const tab = get().tabs.find((t) => t.id === get().current);
  if (tab) closePane(tab.active);
};
export function nextTab() {
  const { tabs, current } = get();
  const i = tabs.findIndex((t) => t.id === current);
  const next = tabs[(i + 1) % tabs.length];
  if (next) update(tabs, { current: next.id });
}
export const selectTab = (id: string) => update(get().tabs, { current: id });
export const focusPane = (tab: string, id: string) => {
  if (get().tabs.find((t) => t.id === tab)?.active !== id) update(get().tabs.map((t) => (t.id === tab ? { ...t, active: id } : t)));
};
export const setSizes = (tab: string, splitId: string, sizes: [number, number]) =>
  update(get().tabs.map((t) => {
    const root = t.id === tab ? replaceNode(t.root, splitId, (n) => ({ ...(n as Split), sizes })) : t.root;
    return root ? { ...t, root } : t;
  }));

export const activePane = (): Pane | undefined => {
  const tab = get().tabs.find((t) => t.id === get().current);
  return tab && panes.get(tab.active);
};
/** Types text into the active terminal. Newlines are not added, so nothing runs by itself. */
export function insertText(text: string): boolean {
  const p = activePane();
  if (!p?.backend) return false;
  p.term.paste(text);
  p.term.focus();
  return true;
}

export function applyTerminalSettings() {
  const s = useApp.getState().settings;
  if (!s) return;
  for (const p of panes.values()) {
    Object.assign(p.term.options, {
      fontFamily: s.terminalFontFamily, fontSize: s.terminalFontSize, scrollback: s.terminalScrollback,
      cursorBlink: s.terminalCursorBlink, theme: terminalTheme(s.terminalTheme),
    });
    p.resize();
  }
}

export function parseLayout(text: string | null): Pick<State, "tabs" | "current"> | null {
  try {
    const v = JSON.parse(text ?? "null") as { tabs?: Tab[]; current?: string | null } | null;
    const valid = (n: Node | undefined): boolean =>
      !!n && typeof n.id === "string" && (n.type === "leaf" || (n.type === "split" && n.children.length === 2 && n.children.every(valid)));
    const tabs = (v?.tabs ?? []).filter((t) => valid(t.root));
    return tabs.length ? { tabs, current: v?.current ?? tabs[0]?.id ?? null } : null;
  } catch {
    return null;
  }
}

/** Brings back the arrangement only. The old shells are gone, so every pane waits to be started. */
export async function restoreLayout() {
  const saved = parseLayout(await api.layout("terminals"));
  if (!saved || get().tabs.length) return;
  const idle = Object.fromEntries(saved.tabs.flatMap((t) => leaves(t.root)).map((l) => [l.id, { status: "idle" } as PaneStatus]));
  set({ ...saved, panes: idle });
}
