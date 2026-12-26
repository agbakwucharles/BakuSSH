export const ACTIONS = {
  palette: { label: "Search connections", keys: "mod+shift+p" },
  newTerminal: { label: "New local terminal", keys: "mod+shift+t" },
  splitRight: { label: "Split terminal right", keys: "mod+shift+d" },
  splitDown: { label: "Split terminal down", keys: "mod+shift+e" },
  closePane: { label: "Close terminal pane", keys: "mod+shift+w" },
  nextTab: { label: "Next terminal tab", keys: "ctrl+tab" },
  find: { label: "Find in terminal", keys: "mod+shift+f" },
  toggleSidebar: { label: "Show or hide the sidebar", keys: "mod+shift+b" },
  settings: { label: "Open settings", keys: "mod+," },
} as const;
export type ActionId = keyof typeof ACTIONS;

export const isMac = typeof navigator !== "undefined" && /Mac/.test(navigator.userAgent);

/** Canonical form of a key press, or null for a lone modifier. */
export function chord(e: Pick<KeyboardEvent, "key" | "code" | "ctrlKey" | "metaKey" | "altKey" | "shiftKey">, mac = isMac): string | null {
  if (["Control", "Shift", "Alt", "Meta"].includes(e.key)) return null;
  const mod = mac ? e.metaKey : e.ctrlKey;
  const parts: string[] = [];
  if (mod) parts.push("mod");
  if (mac && e.ctrlKey) parts.push("ctrl");
  if (!mac && e.metaKey) parts.push("meta");
  if (e.altKey) parts.push("alt");
  if (e.shiftKey) parts.push("shift");
  // Letters use the physical key, so Shift and Option do not change the name.
  const key = /^Key[A-Z]$/.test(e.code) ? e.code.slice(3) : /^Digit\d$/.test(e.code) ? e.code.slice(5) : e.key;
  parts.push(key.toLowerCase());
  return parts.join("+");
}

const normal = (keys: string, mac: boolean) => (mac ? keys : keys.replace(/\bctrl\b/, "mod"));
export function bindings(custom: Record<string, string>, mac = isMac): Map<string, ActionId> {
  const map = new Map<string, ActionId>();
  for (const id of Object.keys(ACTIONS) as ActionId[]) {
    const keys = custom[id] ?? ACTIONS[id].keys;
    if (keys) map.set(normal(keys, mac), id);
  }
  return map;
}

export function pretty(keys: string, mac = isMac): string {
  const names: Record<string, string> = mac
    ? { mod: "⌘", ctrl: "⌃", alt: "⌥", shift: "⇧", meta: "⌘" }
    : { mod: "Ctrl", ctrl: "Ctrl", alt: "Alt", shift: "Shift", meta: "Super" };
  return keys.split("+").map((k) => names[k] ?? (k.length === 1 ? k.toUpperCase() : k.charAt(0).toUpperCase() + k.slice(1))).join(mac ? "" : "+");
}
