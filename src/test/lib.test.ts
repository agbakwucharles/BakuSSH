import { chord, bindings, pretty } from "@/lib/keys";
import { dangers, fill, STARTERS, variables } from "@/lib/snippets";
import { bytes, crumbs, duration, modeString, parseTarget, percent, ratio, sortEntries } from "@/lib/utils";
import { health, level } from "@/components/charts";
import { entry, sample } from "./backend";

describe("formatting", () => {
  it("keeps unavailable values apart from zero", () => {
    expect([bytes(null), percent(null), duration(null)]).toEqual(["–", "–", "–"]);
    expect([bytes(0), percent(0), duration(0)]).toEqual(["0 B", "0%", "0s"]);
    expect(ratio({ total: 0, used: 0 })).toBeNull();
  });
  it("shows sizes and permissions", () => {
    expect(bytes(1536)).toBe("1.5 KB");
    expect(modeString(entry("a", { kind: "dir", mode: 0o750 }))).toBe("drwxr-x---");
    expect(modeString(entry("a", { mode: null }))).toBe("–");
  });
});

describe("paths", () => {
  it("splits Unix and Windows paths", () => {
    expect(crumbs("/srv/app").map((c) => c.path)).toEqual(["/", "/srv", "/srv/app"]);
    expect(crumbs("C:\\Users\\me").map((c) => c.path)).toEqual(["C:\\", "C:\\Users", "C:\\Users\\me"]);
  });
  it("sorts folders first and numbers naturally", () => {
    const list = [entry("f10"), entry("f2"), entry("z", { kind: "dir" })];
    expect(sortEntries(list, "name", false).map((e) => e.name)).toEqual(["z", "f2", "f10"]);
    expect(sortEntries(list, "name", true).map((e) => e.name)).toEqual(["z", "f10", "f2"]);
  });
});

describe("quick connect", () => {
  it.each([
    ["root@example.com", "root", "example.com", 22], ["ssh deploy@10.0.0.1:2222", "deploy", "10.0.0.1", 2222],
    ["a@[::1]:2200", "a", "::1", 2200], ["me@fe80::1", "me", "fe80::1", 22], ["example.com", "fallback", "example.com", 22],
  ])("reads %s", (text, username, host, port) => {
    expect(parseTarget(text, 22, "fallback")).toMatchObject({ username, host, port });
  });
  it.each(["", "root@", "root@host:99999", "root@bad host", "root@-oProxyCommand=x;y"])("refuses %j", (t) => expect(parseTarget(t, 22, "")).toBeNull());
});

describe("snippets", () => {
  it("fills variables as single arguments", () => {
    expect(variables("ls {{dir:/tmp}} {{ name }}")).toEqual([{ name: "dir", fallback: "/tmp" }, { name: "name", fallback: "" }]);
    expect(fill("ls {{dir:/tmp}} {{name}}", { name: "a; rm -rf / 'x'" })).toBe(`ls /tmp 'a; rm -rf / '\\''x'\\'''`);
  });
  it("points out risky commands only", () => {
    expect(dangers("rm -rf /srv/x")).toContain("deletes files");
    expect(dangers("sudo systemctl stop nginx")).toContain("stops a service");
    expect(dangers("ls -la && df -h")).toEqual([]);
    expect(STARTERS.filter((s) => dangers(s.command).length)).toEqual([]);
  });
});

describe("shortcuts", () => {
  const press = (p: Partial<KeyboardEvent>) => ({ key: "P", code: "KeyP", ctrlKey: false, metaKey: false, altKey: false, shiftKey: true, ...p });
  it("uses the platform's main modifier", () => {
    expect(chord(press({ metaKey: true }), true)).toBe("mod+shift+p");
    expect(chord(press({ ctrlKey: true }), false)).toBe("mod+shift+p");
    expect(chord(press({ key: "Shift" }), false)).toBeNull();
  });
  it("applies custom keys and labels", () => {
    expect(bindings({ palette: "mod+k" }, false).get("mod+k")).toBe("palette");
    expect(bindings({}, false).get("mod+tab")).toBe("nextTab");
    expect([pretty("mod+shift+p", true), pretty("mod+shift+p", false)]).toEqual(["⌘⇧P", "Ctrl+Shift+P"]);
  });
});

describe("health", () => {
  const limits = { alertCpu: 90, alertMemory: 90, alertDisk: 90 };
  it("needs readings to call a server healthy", () => {
    expect(health(undefined, limits)).toBe("unknown");
    expect(health(sample({ cpu: null, memory: null, disks: null }), limits)).toBe("unknown");
    expect(health(sample(), limits)).toBe("good");
    expect(health(sample({ cpu: 95 }), limits)).toBe("bad");
    expect(level(80, 90)).toBe("warn");
  });
});
