import { Connections } from "@/features/connections";
import { Files, startTransfer } from "@/features/files";
import { Overlays } from "@/features/overlays";
import { TopBar } from "@/features/shell";
import { Transfers } from "@/features/transfers";
import type { Prompt } from "@/lib/types";
import { start, useApp, withPrivilege } from "@/store/app";
import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { backend, connection, entry, send, session, settings } from "./backend";

const user = () => userEvent.setup({ pointerEventsCheck: 0 });
const boot = { app_info: { version: "0.1.0", platform: "linux", dataDir: "/d", logDir: "/l", username: "me" }, settings_get: settings, conn_list: [connection()], group_list: [], session_list: [], xfer_list: [], tunnel_states: [] };
const online = (tab: "overview" | "processes" | "services" | "containers" | "logs" = "overview") => useApp.setState({ sessions: { c1: session() }, connections: [connection()], view: "server", serverId: "c1", serverTab: tab });

describe("prompts", () => {
  const hostKey: Prompt = { id: "p1", type: "host_key", prompt: { host: "h", port: 22, keyType: "ssh-ed25519", fingerprint: "SHA256:abc", otherTypes: [] } } as unknown as Prompt;
  it("rejects an unknown host key by default and on Escape", async () => {
    const b = backend();
    useApp.setState({ prompts: [hostKey] });
    render(<Overlays />);
    expect(screen.getByRole("button", { name: "Reject" })).toHaveFocus();
    await user().keyboard("{Escape}");
    expect(b.named("prompt_answer")).toEqual([{ id: "p1", reply: { decision: "reject" } }]);
  });
  it("sends a password once and keeps it out of the store", async () => {
    const b = backend();
    useApp.setState({ prompts: [{ id: "p2", type: "secret", prompt: { kind: "password", title: "Password", message: "for h", echo: false, canSave: true } } as unknown as Prompt] });
    render(<Overlays />);
    const input = screen.getByLabelText<HTMLInputElement>("Password", { selector: "input" });
    expect(input.type).toBe("password");
    await user().type(input, "hunter2");
    await user().click(screen.getByRole("button", { name: "Continue" }));
    expect(b.named("prompt_answer")).toEqual([{ id: "p2", reply: { value: "hunter2", save: false } }]);
    expect(input.value).toBe("");
    expect(JSON.stringify(useApp.getState())).not.toContain("hunter2");
  });
});

describe("state", () => {
  it("follows backend events", async () => {
    backend(boot);
    const stop = await start();
    await send("session-state", session());
    expect(useApp.getState().sessions["c1"]?.state.status).toBe("connected");
    await send("session-removed", { id: "c1" });
    expect(useApp.getState().sessions).toEqual({});
    stop();
  });
  it("asks before using sudo, and stops on refusal", async () => {
    backend();
    const run = vi.fn((sudo: boolean) => (sudo ? Promise.resolve("ok") : Promise.reject({ kind: "privilege_required", message: "denied" })));
    const refused = withPrivilege("Restart", run);
    await waitFor(() => expect(useApp.getState().confirm).not.toBeNull());
    useApp.getState().confirm?.resolve(null);
    await expect(refused).rejects.toMatchObject({ kind: "cancelled" });
    expect(run.mock.calls).toEqual([[false]]);
    const allowed = withPrivilege("Restart", run);
    await waitFor(() => expect(useApp.getState().confirm).not.toBeNull());
    useApp.getState().confirm?.resolve("");
    await expect(allowed).resolves.toBe("ok");
  });
});

describe("connections", () => {
  it("saves a new connection and shows backend errors", async () => {
    let bad = true;
    const b = backend({ conn_list: [], group_list: [], conn_save: (a: Record<string, unknown>) => { if (bad) throw { kind: "validation", message: "Enter a host" }; return { ...(a["connection"] as object), id: "n" }; } });
    render(<Connections />);
    await user().click(screen.getAllByRole("button", { name: "New connection" })[0] as HTMLElement);
    await user().click(screen.getByRole("button", { name: "Save" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Enter a host");
    bad = false;
    await user().type(screen.getByLabelText("Host name or IP address"), "example.org");
    await user().click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(b.named("conn_save").at(-1)).toMatchObject({ connection: { host: "example.org", port: 22, username: "me" } });
  });
  it("deletes only after confirmation", async () => {
    const b = backend({ conn_list: [], group_list: [] });
    useApp.setState({ connections: [connection()] });
    render(<><Connections /><Overlays /></>);
    for (const [answer, count] of [["Cancel", 0], ["Delete", 1]] as const) {
      await user().click(screen.getByRole("button", { name: "More actions for web-1" }));
      await user().click(await screen.findByRole("menuitem", { name: "Delete" }));
      await user().click(within(await screen.findByRole("dialog")).getByRole("button", { name: answer }));
      await waitFor(() => expect(b.named("conn_delete")).toHaveLength(count));
    }
  });
  it("quick connects from the search box", async () => {
    const b = backend({ session_quick: session({ id: "q", saved: false }) });
    render(<TopBar />);
    await user().type(screen.getByRole("combobox"), "root@example.org:2222{Enter}");
    expect(b.named("session_quick")).toMatchObject([{ connection: { username: "root", host: "example.org", port: 2222 } }]);
    await waitFor(() => expect(useApp.getState()).toMatchObject({ view: "server", serverId: "q" }));
  });
});

describe("files", () => {
  const files = { edit_list: [], fs_list: (a: Record<string, unknown>) => a["session"] === null ? { path: "/home", entries: [entry("notes.txt", { path: "/home/notes.txt" })] } : { path: "/srv", entries: [entry("app", { kind: "dir" }), entry("a.log"), entry(".env")] } };
  it("lists both sides, hides dotfiles and opens folders", async () => {
    const b = backend(files);
    online();
    render(<Files id="t" server="c1" />);
    const remote = await screen.findByRole("region", { name: "Files on web-1" });
    expect(await within(remote).findByRole("option", { name: /a\.log/ })).toBeInTheDocument();
    expect(within(remote).queryByRole("option", { name: /\.env/ })).toBeNull();
    await user().dblClick(within(remote).getByRole("option", { name: /app/ }));
    await waitFor(() => expect(b.named("fs_list")).toContainEqual({ session: "c1", path: "/srv/app" }));
  });
  it("deletes selected files only after confirmation", async () => {
    const b = backend(files);
    online();
    render(<><Files id="t" server="c1" /><Overlays /></>);
    const remote = await screen.findByRole("region", { name: "Files on web-1" });
    await user().click(await within(remote).findByRole("option", { name: /a\.log/ }));
    within(remote).getByRole("listbox").focus();
    await user().keyboard("{Delete}");
    const box = await screen.findByRole("dialog");
    expect(box).toHaveTextContent("/srv/a.log");
    expect(b.named("fs_delete")).toEqual([]);
    await user().click(within(box).getByRole("button", { name: "Delete" }));
    await waitFor(() => expect(b.named("fs_delete")).toEqual([{ session: "c1", paths: ["/srv/a.log"], confirmed: true }]));
  });
  it("never replaces existing files without a decision", async () => {
    const b = backend({ xfer_conflicts: ["a.log"] });
    const spec = { srcSession: null, srcPath: "/home/a.log", dstSession: "c1", dstDir: "/srv" };
    await startTransfer([spec], () => Promise.resolve(null));
    expect(b.named("xfer_enqueue")).toEqual([]);
    await startTransfer([spec], () => Promise.resolve("rename"));
    expect(b.named("xfer_enqueue")).toEqual([{ specs: [{ ...spec, policy: "rename" }] }]);
  });
  it("shows failures and retries", async () => {
    const b = backend();
    useApp.setState({ transfers: { t: { id: "t", order: 1, kind: "upload", source: "a", destination: "b", dstSession: null, dstDir: "/", status: "failed", error: "Disk full", current: "", bytesDone: 5, bytesTotal: 10, filesDone: 0, filesTotal: 1, skipped: 0, speed: 0, etaSecs: null } } });
    render(<Transfers />);
    expect(screen.getByText("Disk full")).toBeInTheDocument();
    await user().click(screen.getByRole("button", { name: "Retry" }));
    expect(b.named("xfer_retry")).toEqual([{ id: "t" }]);
  });
});

