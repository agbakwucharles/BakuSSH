import { Logs } from "@/features/logs";
import { Overlays } from "@/features/overlays";
import { ServerWorkspace } from "@/features/server";
import { SettingsPage } from "@/features/settings";
import { Snippets } from "@/features/snippets";
import { Sync } from "@/features/sync";
import { Tunnels } from "@/features/tunnels";
import { useApp } from "@/store/app";
import { emit } from "@tauri-apps/api/event";
import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { backend, connection, proc, sample, send, session } from "./backend";

const user = () => userEvent.setup({ pointerEventsCheck: 0 });
const online = (tab: "overview" | "processes" | "services" | "containers" | "logs" = "overview") => useApp.setState({ sessions: { c1: session() }, connections: [connection()], view: "server", serverId: "c1", serverTab: tab });

describe("sync", () => {
  it("previews first and lists deletions before running", async () => {
    const plan = { id: "plan", localPath: "/l", remotePath: "/r", items: [{ rel: "new.txt", isDir: false, action: "upload", reason: "New", size: 3 }, { rel: "old.txt", isDir: false, action: "delete_remote", reason: "Missing", size: 3 }], unchanged: 2, ignoredLinks: 0, extra: 0, deleteEnabled: true };
    const b = backend({ sync_profiles: [], sync_compare: plan, sync_execute: { uploaded: 1, downloaded: 0, deleted: 1, skipped: 0, bytes: 3, failures: [], durationMs: 5, cancelled: false } });
    online();
    render(<><Sync /><Overlays /></>);
    expect(screen.getByLabelText("Also propagate deletions")).not.toBeChecked();
    await user().selectOptions(screen.getByLabelText("Server"), "c1");
    await user().type(screen.getByLabelText("Remote folder"), "/r");
    await user().type(screen.getByLabelText(/Local folder/), "/l");
    await user().click(screen.getByRole("button", { name: "Compare" }));
    await user().click(await screen.findByRole("button", { name: /^Synchronize 2/ }));
    expect(b.named("sync_execute")).toEqual([]);
    const box = await screen.findByRole("dialog");
    expect(box).toHaveTextContent("old.txt");
    await user().click(within(box).getByRole("button", { name: "Synchronize and delete" }));
    expect(await screen.findByText("Synchronization finished")).toBeInTheDocument();
  });
});

describe("server tools", () => {
  it("shows missing metrics as unavailable", async () => {
    backend({ monitor_start: [sample({ cpu: null, uptime: null })] });
    online();
    render(<ServerWorkspace />);
    expect(await screen.findByRole("meter", { name: "CPU" })).toHaveAttribute("aria-valuetext", "Unavailable");
    expect(screen.getAllByText("Unavailable").length).toBeGreaterThan(1);
  });
  it("signals a process only after confirmation", async () => {
    const b = backend({ proc_list: [proc()] });
    online("processes");
    render(<><ServerWorkspace /><Overlays /></>);
    await user().click(await screen.findByRole("button", { name: "Actions for process 4242" }));
    await user().click(await screen.findByRole("menuitem", { name: /KILL/ }));
    const box = await screen.findByRole("dialog");
    expect(b.named("proc_signal")).toEqual([]);
    await user().click(within(box).getByRole("button", { name: "Send KILL" }));
    await waitFor(() => expect(b.named("proc_signal")).toMatchObject([{ session: "c1", pid: 4242, signal: "KILL", elevate: false }]));
  });
  it("explains tools the server does not have", async () => {
    backend({ svc_list: () => { throw { kind: "unsupported", message: "This server does not use systemd" }; } });
    online("services");
    render(<ServerWorkspace />);
    expect(await screen.findByText("This server does not use systemd")).toBeInTheDocument();
  });
  it("keeps log lines that arrive before the stream id", async () => {
    backend({ svc_list: [], log_start: async () => { await emit("log-lines", { id: "s1", lines: [{ ts: null, source: null, level: "error", text: "boom" }] }); return "s1"; } });
    online("logs");
    render(<Logs session={session()} />);
    await user().click(screen.getByRole("button", { name: "Start" }));
    expect(await screen.findByText("boom")).toBeInTheDocument();
    await send("log-lines", { id: "s1", lines: [{ ts: null, source: null, level: "info", text: "fine" }] });
    await user().selectOptions(screen.getByLabelText("Show severity"), "error");
    expect(screen.queryByText("fine")).toBeNull();
    expect(screen.getByText("boom")).toBeInTheDocument();
  });
});

describe("snippets and tunnels", () => {
  it("runs on servers only after reviewing the exact command", async () => {
    const b = backend({ snippet_list: [{ id: "s", name: "List", category: "x", command: "ls {{dir}}", description: "", favorite: false }], snippet_run: [{ sessionId: "c1", code: 0, stdout: "done", stderr: "", truncated: false, error: null }] });
    online();
    render(<><Snippets /><Overlays /></>);
    await user().click(await screen.findByRole("button", { name: "Use" }));
    expect(screen.getByRole("button", { name: /Review and run/ })).toBeDisabled();
    await user().type(screen.getByLabelText("dir"), "/a b");
    await user().click(screen.getByLabelText(/web-1/));
    await user().click(screen.getByRole("button", { name: /Review and run/ }));
    expect(b.named("snippet_run")).toEqual([]);
    await user().click(await screen.findByRole("button", { name: "Run command" }));
    expect(await screen.findByText("done")).toBeInTheDocument();
    expect(b.named("snippet_run")).toMatchObject([{ command: "ls '/a b'" }]);
  });
  it("binds new tunnels to this computer only", async () => {
    const b = backend({ tunnel_list: [] });
    useApp.setState({ connections: [connection()] });
    render(<Tunnels />);
    await user().click((await screen.findAllByRole("button", { name: "New tunnel" }))[0] as HTMLElement);
    const listen = screen.getByLabelText("Listen on (this computer)");
    expect(listen).toHaveValue("127.0.0.1");
    await user().clear(listen);
    await user().type(listen, "0.0.0.0");
    expect(screen.getByText(/Other computers on the network/)).toBeInTheDocument();
    expect(b.named("tunnel_save")).toEqual([]);
  });
});

describe("settings", () => {
  it("saves changes through the backend", async () => {
    const b = backend({ settings_set: (a: Record<string, unknown>) => a["settings"], known_hosts_list: [] });
    render(<SettingsPage />);
    await user().selectOptions(screen.getByLabelText("Theme"), "light");
    await waitFor(() => expect(useApp.getState().settings?.theme).toBe("light"));
    expect(b.named("settings_set")).toHaveLength(1);
  });
  it("refuses a shortcut that would block typing", async () => {
    const b = backend();
    render(<SettingsPage />);
    await user().click(screen.getByRole("button", { name: "Shortcuts" }));
    await user().click(screen.getByRole("button", { name: /Shift\+P|⇧P/ }));
    await user().keyboard("p");
    expect(useApp.getState().toasts.at(-1)?.message).toMatch(/Ctrl, Alt or Command/);
    expect(b.named("settings_set")).toEqual([]);
  });
});
