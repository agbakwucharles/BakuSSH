import type { ITheme } from "@xterm/xterm";

export const TERMINAL_THEMES: Record<string, { label: string; theme: ITheme }> = {
  baku: {
    label: "Baku Dark",
    theme: {
      background: "#0c0c0d", foreground: "#e6e6e8", cursor: "#ff5a5e", cursorAccent: "#0c0c0d", selectionBackground: "#5a2527",
      black: "#26262a", red: "#ff5a5e", green: "#4ec964", yellow: "#e9b949", blue: "#5aa2f0", magenta: "#d58be0", cyan: "#4cc4c0", white: "#d3d3d7",
      brightBlack: "#74747e", brightRed: "#ff8a8d", brightGreen: "#7fdd8f", brightYellow: "#f4d27c", brightBlue: "#8cc0f7", brightMagenta: "#e5b0ec", brightCyan: "#83dcd9", brightWhite: "#ffffff",
    },
  },
  light: {
    label: "Baku Light",
    theme: {
      background: "#ffffff", foreground: "#1d1d20", cursor: "#c81e23", cursorAccent: "#ffffff", selectionBackground: "#f3c9ca",
      black: "#1d1d20", red: "#b5161b", green: "#0a7a1c", yellow: "#8a5a00", blue: "#1b5fb8", magenta: "#8a2f98", cyan: "#0b7472", white: "#6b6b74",
      brightBlack: "#5c5c66", brightRed: "#d42a30", brightGreen: "#14892a", brightYellow: "#9c6900", brightBlue: "#2a78d6", brightMagenta: "#a044ae", brightCyan: "#148a87", brightWhite: "#303035",
    },
  },
  nightshift: {
    label: "Night Shift",
    theme: {
      background: "#11151c", foreground: "#c9d3e0", cursor: "#f0b429", selectionBackground: "#2d3a50",
      black: "#1d2430", red: "#ee6d72", green: "#8cc570", yellow: "#e5c07b", blue: "#6cb2ef", magenta: "#c586dd", cyan: "#5cc0c7", white: "#b9c2d0",
      brightBlack: "#6d7a8f", brightRed: "#f58d91", brightGreen: "#a8d98f", brightYellow: "#f1d59b", brightBlue: "#93c8f5", brightMagenta: "#d8a6ea", brightCyan: "#86d5da", brightWhite: "#f2f5f9",
    },
  },
  contrast: {
    label: "High Contrast",
    theme: {
      background: "#000000", foreground: "#ffffff", cursor: "#ffff00", selectionBackground: "#0050a0",
      black: "#000000", red: "#ff6060", green: "#50ff50", yellow: "#ffff50", blue: "#70a8ff", magenta: "#ff80ff", cyan: "#60ffff", white: "#ffffff",
      brightBlack: "#a0a0a0", brightRed: "#ff9090", brightGreen: "#90ff90", brightYellow: "#ffff90", brightBlue: "#a0c8ff", brightMagenta: "#ffb0ff", brightCyan: "#a0ffff", brightWhite: "#ffffff",
    },
  },
};
export const terminalTheme = (name: string): ITheme => (TERMINAL_THEMES[name] ?? TERMINAL_THEMES["baku"])?.theme ?? {};
