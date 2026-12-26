import { api } from "@/lib/ipc";
import type { Sample } from "@/lib/types";
import { listen } from "@tauri-apps/api/event";
import { useEffect } from "react";
import { create } from "zustand";
import { isConnected, useApp } from "./app";

const LIMIT = 720;
interface Series { samples: Sample[]; error: string | null }
export const useSeries = create<Record<string, Series>>(() => ({}));
const EMPTY: Series = { samples: [], error: null };

void listen<{ id: string; sample: Sample }>("monitor-sample", ({ payload: { id, sample } }) =>
  useSeries.setState((s) => ({ [id]: { samples: [...(s[id]?.samples ?? []).slice(1 - LIMIT), sample], error: null } })),
);
void listen<{ id: string; message: string }>("monitor-error", ({ payload: { id, message } }) =>
  useSeries.setState((s) => ({ [id]: { samples: s[id]?.samples ?? [], error: message } })),
);

/** Poll a server only while something on screen (or an alert) needs it. */
export function useMonitor(id: string | null, enabled = true): Series {
  const connected = useApp((s) => (id ? isConnected(s.sessions[id]) : false));
  useEffect(() => {
    if (!id || !connected || !enabled) return;
    const started = api.startMonitor(id).then(
      (history) => {
        useSeries.setState({ [id]: { samples: history, error: null } });
        return true;
      },
      () => false,
    );
    // Stopping waits for the start, so the two can never be processed out of order.
    return () => void started.then((ok) => (ok ? api.stopMonitor(id) : undefined));
  }, [id, connected, enabled]);
  return useSeries((s) => (id ? s[id] : undefined) ?? EMPTY);
}
