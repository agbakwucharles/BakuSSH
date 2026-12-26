import { Button, IconButton } from "@/components/ui/button";
import { Dialog } from "@/components/ui/dialog";
import { Checkbox, Field, Input } from "@/components/ui/form";
import { api } from "@/lib/ipc";
import type { Prompt } from "@/lib/types";
import { dismiss, fail, useApp } from "@/store/app";
import { CircleAlert, CircleCheck, Info, KeyRound, ShieldAlert, TriangleAlert, X } from "lucide-react";
import { useRef, useState } from "react";

function HostKey({ p }: { p: Extract<Prompt, { type: "host_key" }> }) {
  const answer = (decision: "reject" | "once" | "always") => void api.answerPrompt(p.id, { decision }).catch(fail);
  const { host, port, keyType, fingerprint, otherTypes } = p.prompt;
  return (
    <Dialog title="Unknown host key" onClose={() => answer("reject")} footer={
      <>
        <Button onClick={() => answer("reject")} autoFocus>Reject</Button>
        <Button onClick={() => answer("once")}>Connect once</Button>
        <Button variant="primary" onClick={() => answer("always")}>Trust and save</Button>
      </>
    }>
      <div className="flex gap-3">
        <ShieldAlert className="mt-0.5 size-5 shrink-0 text-warn" />
        <div className="min-w-0 space-y-3">
          <p>This is the first connection to <b className="selectable">{host}:{port}</b>. Compare the fingerprint with one from the server's administrator before trusting it.</p>
          <dl className="selectable grid grid-cols-[auto_1fr] gap-x-3 gap-y-1 rounded-md border bg-bg p-2.5 font-mono text-xs">
            <dt className="text-muted">Type</dt><dd>{keyType}</dd>
            <dt className="text-muted">SHA-256</dt><dd className="break-all">{fingerprint.replace(/^SHA256:/, "")}</dd>
          </dl>
          {otherTypes.length > 0 && <p className="text-warn">You already trust a different type of key for this host ({otherTypes.join(", ")}). That can be normal after a server update, but check it.</p>}
        </div>
      </div>
    </Dialog>
  );
}

function SecretPrompt({ p }: { p: Extract<Prompt, { type: "secret" }> }) {
  // The value stays in the input element and is sent once; it never enters application state.
  const input = useRef<HTMLInputElement>(null);
  const [save, setSave] = useState(false);
  const { title, message, echo, canSave, kind } = p.prompt;
  const cancel = () => void api.answerPrompt(p.id, {}).catch(fail);
  const submit = () => {
    const el = input.current;
    if (!el) return;
    void api.answerPrompt(p.id, { value: el.value, save }).catch(fail);
    el.value = "";
  };
  return (
    <Dialog title={title} onClose={cancel} width="max-w-md" footer={<><Button onClick={cancel}>Cancel</Button><Button variant="primary" onClick={submit}>Continue</Button></>}>
      <form className="space-y-3" onSubmit={(e) => { e.preventDefault(); submit(); }}>
        <p className="selectable flex gap-2.5 whitespace-pre-wrap break-words"><KeyRound className="mt-0.5 size-4 shrink-0 text-muted" />{message}</p>
        <Input ref={input} type={echo ? "text" : "password"} aria-label={title} autoFocus autoComplete="off" />
        {canSave && <Checkbox checked={save} onChange={setSave}>Save in the system credential store</Checkbox>}
        {kind === "sudo" && <p className="text-xs text-muted">Used once for this command and never stored.</p>}
      </form>
    </Dialog>
  );
}

function Confirm() {
  const { confirm: c, set } = useApp();
  const [value, setValue] = useState(c?.input?.value ?? "");
  if (!c) return null;
  const close = (v: string | null) => {
    set({ confirm: null });
    c.resolve(v);
  };
  const ok = () => close(c.input ? value.trim() || null : "");
  return (
    <Dialog title={c.title} description={c.body} width="max-w-md" onClose={() => close(null)} footer={
      <>
        <Button onClick={() => close(null)} autoFocus={!c.input}>Cancel</Button>
        <Button variant="primary" onClick={ok} disabled={!!c.input && !value.trim()}>{c.confirm ?? "Continue"}</Button>
      </>
    }>
      {c.items && (
        <ul className="selectable mt-2 max-h-44 overflow-auto rounded-md border bg-bg p-2 font-mono text-xs">
          {c.items.slice(0, 200).map((i) => <li key={i} className="truncate">{i}</li>)}
          {c.items.length > 200 && <li className="text-muted">and {c.items.length - 200} more</li>}
        </ul>
      )}
      {c.input && (
        <form onSubmit={(e) => { e.preventDefault(); if (value.trim()) ok(); }}>
          <Field label={c.input.label}><Input autoFocus value={value} placeholder={c.input.placeholder} onChange={(e) => setValue(e.target.value)} onFocus={(e) => e.target.select()} /></Field>
        </form>
      )}
    </Dialog>
  );
}

const ICONS = { info: Info, success: CircleCheck, warning: TriangleAlert, error: CircleAlert };
const TONES = { info: "text-muted", success: "text-good", warning: "text-warn", error: "text-bad" };

export function Overlays() {
  const { prompts, confirm, toasts } = useApp();
  const p = prompts[0];
  return (
    <>
      {p?.type === "host_key" && <HostKey key={p.id} p={p} />}
      {p?.type === "secret" && <SecretPrompt key={p.id} p={p} />}
      {!p && confirm && <Confirm key={confirm.title + (confirm.body ?? "")} />}
      <div aria-live="polite" className="fixed bottom-8 right-3 z-50 flex w-96 flex-col gap-2">
        {toasts.map((t) => {
          const Icon = ICONS[t.level];
          return (
            <div key={t.id} role={t.level === "error" ? "alert" : "status"} className="flex items-start gap-2.5 rounded-md border bg-panel p-2.5 shadow-xl">
              <Icon className={`mt-0.5 size-4 shrink-0 ${TONES[t.level]}`} />
              <p className="selectable max-h-40 min-w-0 flex-1 overflow-auto whitespace-pre-wrap break-words">{t.message}</p>
              {t.action && <Button size="sm" variant="primary" onClick={() => { t.action?.run(); dismiss(t.id); }}>{t.action.label}</Button>}
              <IconButton label="Dismiss" size="iconSm" onClick={() => dismiss(t.id)}><X /></IconButton>
            </div>
          );
        })}
      </div>
    </>
  );
}
