import { Empty, StateDot } from "@/components/common";
import { Button, IconButton } from "@/components/ui/button";
import { Input } from "@/components/ui/form";
import { ContextMenu, Menu, type MenuItem } from "@/components/ui/menu";
import { cn } from "@/lib/utils";
import { isConnected, useApp } from "@/store/app";
import { activePane, closePane, closeTab, focusPane, leaves, openTab, pane, selectTab, setSizes, split, useTerms, type Leaf, type Node, type Tab } from "@/store/terminals";
import { ArrowDown, ArrowUp, Columns2, Plus, Rows2, Search, SquareTerminal, X } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { Group, Panel, Separator } from "react-resizable-panels";

const useName = () => {
  const { sessions, connections } = useApp();
  return (id: string | null) => (id === null ? "Local shell" : (sessions[id]?.name ?? connections.find((c) => c.id === id)?.name ?? "Closed server"));
};

function PaneView({ tab, leaf, solo }: { tab: Tab; leaf: Leaf; solo: boolean }) {
  const host = useRef<HTMLDivElement>(null);
  const status = useTerms((s) => s.panes[leaf.id]) ?? { status: "idle" as const };
  const name = useName();
  const active = tab.active === leaf.id;
  useEffect(() => {
    const el = host.current;
    if (!el) return;
    const p = pane(leaf);
    p.attach(el);
    let frame = 0;
    const observer = new ResizeObserver(() => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(() => p.resize());
    });
    observer.observe(el);
    return () => {
      observer.disconnect();
      cancelAnimationFrame(frame);
      p.element.remove();
    };
  }, [leaf]);
  useEffect(() => {
    if (active && status.status === "open") pane(leaf).term.focus();
  }, [active, leaf, status.status]);
  const items: MenuItem[] = [
    { label: "Copy", run: () => pane(leaf).copy() }, { label: "Paste", run: () => void pane(leaf).paste() }, { label: "Select all", run: () => pane(leaf).term.selectAll() },
    { label: "Clear scrollback", run: () => pane(leaf).term.clear() }, "-",
    { label: "Split right", run: () => split("horizontal") }, { label: "Split down", run: () => split("vertical") }, "-",
    { label: "Close", danger: true, run: () => closePane(leaf.id) },
  ];
  return (
    <ContextMenu items={items} onOpen={() => focusPane(tab.id, leaf.id)}>
      <div className={cn("relative h-full w-full", !solo && (active ? "outline outline-1 -outline-offset-1 outline-accent" : "opacity-85"))} onMouseDownCapture={() => focusPane(tab.id, leaf.id)}>
        <div ref={host} className="h-full w-full overflow-hidden" />
        {status.status !== "open" && (
          <div className="absolute inset-x-0 bottom-0 flex items-center gap-3 border-t bg-panel px-3 py-2" role="status">
            <span className="min-w-0 flex-1 truncate">
              {status.status === "opening" ? `Opening ${name(leaf.session)}…` : status.status === "ended" ? status.reason : `${name(leaf.session)} from your last session. The earlier shell is no longer running.`}
            </span>
            {status.status !== "opening" && (<><Button size="sm" variant="primary" onClick={() => void pane(leaf).start()}>Start new shell</Button><Button size="sm" onClick={() => closePane(leaf.id)}>Close</Button></>)}
          </div>
        )}
      </div>
    </ContextMenu>
  );
}

function NodeView({ tab, node, solo }: { tab: Tab; node: Node; solo: boolean }) {
  if (node.type === "leaf") return <PaneView key={node.id} tab={tab} leaf={node} solo={solo} />;
  const [a, b] = node.children;
  const sep = node.dir === "horizontal" ? "w-1" : "h-1";
  return (
    <Group orientation={node.dir} defaultLayout={{ [a.id]: node.sizes[0], [b.id]: node.sizes[1] }}
      onLayoutChanged={(l) => { const x = l[a.id]; const y = l[b.id]; if (x && y && Math.abs(x - node.sizes[0]) > 0.5) setSizes(tab.id, node.id, [x, y]); }}>
      <Panel id={a.id} minSize="10%"><NodeView tab={tab} node={a} solo={solo} /></Panel>
      <Separator className={cn("bg-line transition-colors hover:bg-accent", sep)} />
      <Panel id={b.id} minSize="10%"><NodeView tab={tab} node={b} solo={solo} /></Panel>
    </Group>
  );
}

function Find() {
  const [q, setQ] = useState("");
  const [none, setNone] = useState(false);
  const go = (back: boolean, text = q) => {
    const s = activePane()?.search;
    if (!s || !text) return setNone(false);
    setNone(!(back ? s.findPrevious(text) : s.findNext(text)));
  };
  const close = () => {
    activePane()?.search.clearDecorations();
    useTerms.setState({ finding: false });
    activePane()?.term.focus();
  };
  return (
    <div className="absolute right-3 top-2 z-20 flex items-center gap-1 rounded-md border bg-panel p-1 shadow-xl">
      <Input autoFocus aria-label="Find in terminal" placeholder="Find" value={q} className={cn("w-52", none && "border-bad")}
        onChange={(e) => { setQ(e.target.value); go(true, e.target.value); }}
        onKeyDown={(e) => { if (e.key === "Enter") go(!e.shiftKey); if (e.key === "Escape") close(); }} />
      <IconButton label="Previous match" size="iconSm" onClick={() => go(true)}><ArrowUp /></IconButton>
      <IconButton label="Next match" size="iconSm" onClick={() => go(false)}><ArrowDown /></IconButton>
      <IconButton label="Close search" size="iconSm" onClick={close}><X /></IconButton>
    </div>
  );
}

/** All terminals, or only those of one server. */
export function Terminals({ server }: { server?: string }) {
  const { tabs, current, finding } = useTerms();
  const { sessions, connections } = useApp();
  const name = useName();
  const shown = server ? tabs.filter((t) => leaves(t.root).some((l) => l.session === server)) : tabs;
  const tab = shown.find((t) => t.id === current) ?? shown.at(-1);
  useEffect(() => {
    if (tab && tab.id !== current) selectTab(tab.id);
  }, [tab, current]);
  const live = Object.values(sessions).filter(isConnected);
  const choices: MenuItem[] = [
    { label: "Local shell", run: () => openTab(null) }, ...(live.length ? ["-" as const] : []), ...live.map((s) => ({ label: s.name, run: () => openTab(s.id) })),
    ...(connections.length ? ["-" as const] : []), ...connections.filter((c) => !live.some((s) => s.id === c.id)).slice(0, 12).map((c) => ({ label: c.name, hint: "connect", run: () => openTab(c.id) })),
  ];
  const add = server ? <IconButton label="New terminal" onClick={() => openTab(server)}><Plus /></IconButton>
    : <Menu items={choices} align="start"><IconButton label="New terminal"><Plus /></IconButton></Menu>;
  return (
    <div className="flex h-full flex-col">
      <div className="flex h-9 shrink-0 items-center gap-1 border-b bg-panel px-1.5">
        <div role="tablist" aria-label="Terminals" className="flex min-w-0 items-center gap-1 overflow-x-auto">
          {shown.map((t) => {
            const all = leaves(t.root);
            const first = all.find((l) => l.id === t.active) ?? all[0];
            return (
              <div key={t.id} className={cn("flex h-7 max-w-52 shrink-0 items-center rounded-md text-muted hover:bg-raised", t.id === tab?.id && "bg-raised text-fg")} onAuxClick={(e) => e.button === 1 && closeTab(t.id)}>
                <button type="button" role="tab" aria-selected={t.id === tab?.id} onClick={() => selectTab(t.id)} className="flex min-w-0 items-center gap-2 pl-2">
                  {first?.session ? <StateDot session={sessions[first.session]} /> : <SquareTerminal className="size-3.5" />}
                  <span className="truncate">{name(first?.session ?? null)}{all.length > 1 && ` (${all.length})`}</span>
                </button>
                <IconButton label="Close tab" size="iconSm" onClick={() => closeTab(t.id)}><X /></IconButton>
              </div>
            );
          })}
        </div>
        {add}
        <span className="ml-auto" />
        <IconButton label="Find" disabled={!tab} onClick={() => useTerms.setState({ finding: true })}><Search /></IconButton>
        <IconButton label="Split right" disabled={!tab} onClick={() => split("horizontal")}><Columns2 /></IconButton>
        <IconButton label="Split down" disabled={!tab} onClick={() => split("vertical")}><Rows2 /></IconButton>
      </div>
      <div className="relative min-h-0 flex-1 bg-bg">
        {finding && tab && <Find />}
        {tab ? <NodeView key={tab.id} tab={tab} node={tab.root} solo={tab.root.type === "leaf"} /> : (
          <Empty icon={SquareTerminal} title="No open terminals" action={<Button variant="primary" onClick={() => openTab(server ?? null)}><Plus />{server ? "Open terminal" : "Open local shell"}</Button>}>
            {server ? "Open as many shells as you need. They share one SSH connection." : "Start a local shell, or connect to a server and open one there."}
          </Empty>
        )}
      </div>
    </div>
  );
}
