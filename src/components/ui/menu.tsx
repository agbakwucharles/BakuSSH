import { cn } from "@/lib/utils";
import { ContextMenu as C, DropdownMenu as D } from "radix-ui";
import type { ReactNode } from "react";

export type MenuItem = { label: string; run: () => void; danger?: boolean; disabled?: boolean; hint?: string } | "-";
const content = "z-50 min-w-44 rounded-md border border-line bg-panel p-1 shadow-xl";
const item = "flex h-6.5 items-center justify-between gap-6 rounded-sm px-2 text-[13px] outline-none data-[disabled]:opacity-40 data-[highlighted]:bg-raised";

export function Menu({ items, children, align = "end" }: { items: MenuItem[]; children: ReactNode; align?: "start" | "end" }) {
  return (
    <D.Root>
      <D.Trigger asChild>{children}</D.Trigger>
      <D.Portal>
        <D.Content align={align} sideOffset={4} className={content}>
          {items.map((i, n) => i === "-" ? <D.Separator key={n} className="my-1 h-px bg-line" /> : (
            <D.Item key={i.label} disabled={i.disabled} onSelect={i.run} className={cn(item, i.danger && "text-bad")}>
              {i.label}{i.hint && <span className="text-xs text-muted">{i.hint}</span>}
            </D.Item>
          ))}
        </D.Content>
      </D.Portal>
    </D.Root>
  );
}

export function ContextMenu({ items, children, onOpen }: { items: MenuItem[]; children: ReactNode; onOpen?: () => void }) {
  return (
    <C.Root onOpenChange={(o) => o && onOpen?.()}>
      <C.Trigger asChild>{children}</C.Trigger>
      <C.Portal>
        <C.Content className={content}>
          {items.map((i, n) => i === "-" ? <C.Separator key={n} className="my-1 h-px bg-line" /> : (
            <C.Item key={i.label} disabled={i.disabled} onSelect={i.run} className={cn(item, i.danger && "text-bad")}>
              {i.label}{i.hint && <span className="text-xs text-muted">{i.hint}</span>}
            </C.Item>
          ))}
        </C.Content>
      </C.Portal>
    </C.Root>
  );
}
