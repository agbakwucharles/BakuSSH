import { cn } from "@/lib/utils";
import { Check } from "lucide-react";
import { Checkbox as RCheckbox, Switch as RSwitch } from "radix-ui";
import { useId, type ComponentProps, type ReactNode } from "react";

const box = "rounded-md border border-line bg-bg px-2 text-[13px] text-fg placeholder:text-muted disabled:opacity-50 selectable";

export const Input = ({ className, ...p }: ComponentProps<"input">) => (
  <input spellCheck={false} autoCapitalize="off" autoCorrect="off" className={cn(box, "h-7 w-full min-w-0", className)} {...p} />
);
export const Textarea = ({ className, ...p }: ComponentProps<"textarea">) => (
  <textarea spellCheck={false} className={cn(box, "w-full py-1.5 font-mono text-xs leading-5", className)} {...p} />
);
export const Select = ({ className, ...p }: ComponentProps<"select">) => <select className={cn(box, "h-7 min-w-0 cursor-default", className)} {...p} />;

export function Switch({ checked, onChange, label, disabled }: { checked: boolean; onChange: (v: boolean) => void; label: string; disabled?: boolean }) {
  return (
    <RSwitch.Root checked={checked} onCheckedChange={onChange} aria-label={label} disabled={disabled}
      className="h-4.5 w-8 shrink-0 rounded-full border border-muted bg-raised p-px transition-colors data-[state=checked]:border-accent data-[state=checked]:bg-accent disabled:opacity-50">
      <RSwitch.Thumb className="block size-3.5 rounded-full bg-muted transition-transform data-[state=checked]:translate-x-3.5 data-[state=checked]:bg-white" />
    </RSwitch.Root>
  );
}

export function Checkbox({ checked, onChange, label, children, disabled }: { checked: boolean; onChange: (v: boolean) => void; label?: string; children?: ReactNode; disabled?: boolean }) {
  const id = useId();
  return (
    <span className="inline-flex items-center gap-2">
      <RCheckbox.Root id={id} checked={checked} disabled={disabled} aria-label={label} onCheckedChange={(v) => onChange(v === true)}
        className="grid size-4 shrink-0 place-items-center rounded-sm border border-muted bg-bg data-[state=checked]:border-accent data-[state=checked]:bg-accent disabled:opacity-50">
        <RCheckbox.Indicator><Check className="size-3 text-white" strokeWidth={3} /></RCheckbox.Indicator>
      </RCheckbox.Root>
      {children && <label htmlFor={id}>{children}</label>}
    </span>
  );
}

export function Field({ label, hint, children, className }: { label: string; hint?: ReactNode; children: ReactNode; className?: string }) {
  return (
    <label className={cn("flex min-w-0 flex-col gap-1", className)}>
      <span className="text-xs font-medium text-muted">{label}</span>
      {children}
      {hint && <span className="text-xs text-muted">{hint}</span>}
    </label>
  );
}

export function NumberInput({ value, onChange, min, max, ...p }: Omit<ComponentProps<"input">, "onChange" | "value"> & { value: number | null; onChange: (v: number | null) => void; min: number; max: number }) {
  return (
    <Input type="number" min={min} max={max} value={value ?? ""}
      onChange={(e) => onChange(e.target.value === "" ? null : Math.min(max, Math.max(0, Math.trunc(Number(e.target.value)))))} {...p} />
  );
}
