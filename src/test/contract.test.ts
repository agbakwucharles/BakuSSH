import ipc from "@/lib/ipc.ts?raw";
import wiring from "../../src-tauri/src/app.rs?raw";
import commands from "../../src-tauri/src/commands.rs?raw";

/** The two sides of the bridge are written in different languages, so nothing else catches a renamed command or argument. */
const camel = (s: string) => s.replace(/_([a-z])/g, (_, c: string) => c.toUpperCase());
const registered = new Set([...wiring.matchAll(/\bc::(\w+)/g)].map((m) => m[1]));
const rust = new Map([...commands.matchAll(/#\[tauri::command[^\]]*\]\s*pub (?:async )?fn (\w+)(?:<[^>]*>)?\(([\s\S]*?)\)\s*(?:->|\{)/g)].map((m) => {
  const params = [...(m[2] ?? "").matchAll(/(?:^|[,(\n])\s*(\w+):\s*([^,\n]+)/g)].filter((p) => !/^(S\b|AppHandle|tauri::|Window|WebviewWindow|State)/.test(p[2] ?? "")).map((p) => camel(p[1] ?? ""));
  return [m[1] ?? "", params];
}));
const used = [...ipc.matchAll(/call(?:<.*?>)?\("(\w+)"(?:,\s*\{([\s\S]*?)\}\))?/g)].map((m) => ({ cmd: m[1] ?? "", args: (m[2] ?? "").split(",").map((a) => a.split(":")[0]?.trim() ?? "").filter(Boolean) }));

it("finds the commands", () => {
  expect(used.length).toBeGreaterThan(70);
  expect(rust.size).toBeGreaterThan(70);
});
it.each(used)("$cmd matches the Rust command", ({ cmd, args }) => {
  expect(registered).toContain(cmd);
  expect([...args].sort()).toEqual([...(rust.get(cmd) ?? [])].sort());
});
it("exposes no command the interface does not use", () => {
  const known = new Set(used.map((u) => u.cmd));
  expect([...registered].filter((c) => c && !known.has(c))).toEqual([]);
});
