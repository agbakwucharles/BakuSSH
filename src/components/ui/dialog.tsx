import { cn } from "@/lib/utils";
import { X } from "lucide-react";
import { Dialog as R } from "radix-ui";
import type { ReactNode } from "react";
import { IconButton } from "./button";

export function Dialog({ title, description, onClose, children, footer, width = "max-w-lg", closable = true }: {
  title: string; description?: ReactNode; onClose: () => void; children?: ReactNode; footer?: ReactNode; width?: string; closable?: boolean;
}) {
  return (
    <R.Root open onOpenChange={(o) => !o && onClose()}>
      <R.Portal>
        <R.Overlay className="fixed inset-0 z-40 bg-black/55" />
        <R.Content onPointerDownOutside={(e) => e.preventDefault()} {...(description ? {} : { "aria-describedby": undefined })}
          className={cn("fixed left-1/2 top-1/2 z-50 flex max-h-[88vh] w-[calc(100vw-3rem)] -translate-x-1/2 -translate-y-1/2 flex-col rounded-md border border-line bg-panel shadow-2xl", width)}>
          <header className="flex items-center justify-between gap-3 border-b px-4 py-2.5">
            <R.Title className="truncate text-sm font-semibold">{title}</R.Title>
            {closable && <R.Close asChild><IconButton label="Close" size="iconSm"><X /></IconButton></R.Close>}
          </header>
          <div className="min-h-0 flex-1 overflow-auto px-4 py-3">
            {description && <R.Description asChild><div className="selectable whitespace-pre-wrap break-words text-fg">{description}</div></R.Description>}
            {children}
          </div>
          {footer && <footer className="flex items-center justify-end gap-2 border-t px-4 py-2.5">{footer}</footer>}
        </R.Content>
      </R.Portal>
    </R.Root>
  );
}
