import { CircleAlert } from "lucide-react";
import { Component, useEffect, useState, type ReactNode } from "react";
import { Empty, Spinner } from "./components/common";
import { Button } from "./components/ui/button";
import { Connections } from "./features/connections";
import { Dashboard } from "./features/dashboard";
import { Files } from "./features/files";
import { Overlays } from "./features/overlays";
import { ServerWorkspace } from "./features/server";
import { SettingsPage } from "./features/settings";
import { Sidebar, StatusBar, TopBar } from "./features/shell";
import { Snippets } from "./features/snippets";
import { Terminals } from "./features/terminals";
import { Transfers } from "./features/transfers";
import { Tunnels } from "./features/tunnels";
import { api, AppError } from "./lib/ipc";
import { bindings, chord, type ActionId } from "./lib/keys";
import { isConnected, start, useApp, type View } from "./store/app";
import { applyTerminalSettings, closeActivePane, nextTab, openTab, restoreLayout, split, useTerms } from "./store/terminals";

/** A rendering fault in one view must not take the terminals and transfers down with it. */
class Boundary extends Component<{ children: ReactNode }, { error: Error | null }> {
  override state = { error: null as Error | null };
  static getDerivedStateFromError(error: Error) {
    return { error };
  }
  override render() {
    if (!this.state.error) return this.props.children;
    return (
      <Empty icon={CircleAlert} title="This view stopped working" action={<Button onClick={() => this.setState({ error: null })}>Reload view</Button>}>
        {this.state.error.message}
      </Empty>
    );
  }
}

const VIEWS: Record<View, () => ReactNode> = {
  dashboard: () => <Dashboard />,
  connections: () => <Connections />,
  terminals: () => <Terminals />,
  files: () => <Files key="files" id="files" />,
  transfers: () => <Transfers />,
  snippets: () => <Snippets />,
  tunnels: () => <Tunnels />,
  settings: () => <SettingsPage />,
  server: () => <ServerWorkspace />,
};

export function runAction(id: ActionId) {
  const app = useApp.getState();
  const inTerminal = app.view === "terminals" || (app.view === "server" && app.serverTab === "terminal");
  switch (id) {
    case "palette": return document.getElementById("connection-search")?.focus();
    case "newTerminal":
      app.set({ view: "terminals" });
      return openTab(null);
    case "settings": return app.set({ view: "settings" });
    case "toggleSidebar": return app.set({ sidebar: !app.sidebar });
  }
  if (!inTerminal) return;
  if (id === "splitRight") split("horizontal");
  else if (id === "splitDown") split("vertical");
  else if (id === "closePane") closeActivePane();
  else if (id === "nextTab") nextTab();
  else if (id === "find") useTerms.setState({ finding: true });
}

function useTheme(theme: string | undefined) {
  useEffect(() => {
    const media = matchMedia("(prefers-color-scheme: dark)");
    const apply = () => document.documentElement.classList.toggle("dark", theme === "system" ? media.matches : theme !== "light");
    apply();
    media.addEventListener("change", apply);
    return () => media.removeEventListener("change", apply);
  }, [theme]);
}

/** Alerts and stored history need polling even when no chart is on screen. */
function useBackgroundMonitoring() {
  const active = useApp((s) => Boolean(s.settings?.alertsEnabled || s.settings?.monitorStore));
  const ids = useApp((s) => Object.values(s.sessions).filter(isConnected).map((x) => x.id).sort().join("\n"));
  useEffect(() => {
    if (!active || !ids) return;
    const list = ids.split("\n").map((id) => ({ id, started: api.startMonitor(id).then(() => true, () => false) }));
    return () => list.forEach(({ id, started }) => void started.then((ok) => (ok ? api.stopMonitor(id) : undefined)));
  }, [active, ids]);
}

export function App() {
  const { ready, settings, view, sidebar } = useApp();
  const [error, setError] = useState<AppError | null>(null);
  useTheme(settings?.theme);
  useBackgroundMonitoring();

  useEffect(() => {
    let stop: (() => void) | undefined;
    let gone = false;
    start().then(async (s) => {
      if (gone) return s();
      stop = s;
      const saved = await api.layout("shell").catch(() => null);
      if (saved) useApp.setState({ sidebar: saved !== "collapsed" });
      await restoreLayout().catch(() => undefined);
    }, (e: unknown) => setError(AppError.from(e)));
    return () => {
      gone = true;
      stop?.();
    };
  }, []);
  useEffect(() => {
    if (ready) void api.saveLayout("shell", sidebar ? "open" : "collapsed").catch(() => undefined);
  }, [sidebar, ready]);
  useEffect(applyTerminalSettings, [settings]);

  useEffect(() => {
    const keys = bindings(settings?.keybindings ?? {});
    const onKey = (e: KeyboardEvent) => {
      const c = chord(e);
      const action = c && keys.get(c);
      if (!action || document.querySelector("[role=dialog], [data-recording]")) return;
      e.preventDefault();
      runAction(action);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [settings?.keybindings]);
  useEffect(() => {
    // Only the app's own menus are useful; text fields keep the system one.
    const block = (e: MouseEvent) => {
      if (!(e.target as HTMLElement).closest("input, textarea, .selectable")) e.preventDefault();
    };
    window.addEventListener("contextmenu", block);
    return () => window.removeEventListener("contextmenu", block);
  }, []);

  if (error) {
    return <Empty icon={CircleAlert} title="BakuSSH could not start">{error.message}</Empty>;
  }
  if (!ready) return <Spinner label="Starting…" />;
  return (
    <div className="flex h-full flex-col">
      <TopBar />
      <div className="flex min-h-0 flex-1">
        <Sidebar />
        <main className="min-w-0 flex-1"><Boundary key={view}>{VIEWS[view]()}</Boundary></main>
      </div>
      <StatusBar />
      <Overlays />
    </div>
  );
}
