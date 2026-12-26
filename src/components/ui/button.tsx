import { cn } from "@/lib/utils";
import { cva, type VariantProps } from "class-variance-authority";
import { Slot } from "radix-ui";
import type { ComponentProps } from "react";

const variants = cva(
  "inline-flex shrink-0 items-center justify-center gap-1.5 whitespace-nowrap rounded-md border text-[13px] font-medium transition-colors disabled:pointer-events-none disabled:opacity-45 [&_svg]:size-3.5 [&_svg]:shrink-0",
  {
    variants: {
      variant: {
        default: "border-line bg-raised text-fg hover:border-muted",
        primary: "border-accent bg-accent text-accent-fg hover:brightness-110",
        danger: "border-line bg-raised text-bad hover:border-bad",
        ghost: "border-transparent bg-transparent text-muted hover:bg-raised hover:text-fg",
      },
      size: { default: "h-7 px-2.5", sm: "h-6 px-2 text-xs", icon: "size-7", iconSm: "size-6" },
    },
    defaultVariants: { variant: "default", size: "default" },
  },
);

export interface ButtonProps extends ComponentProps<"button">, VariantProps<typeof variants> {
  asChild?: boolean;
}
export function Button({ className, variant, size, asChild, ...props }: ButtonProps) {
  const Comp = asChild ? Slot.Root : "button";
  return <Comp type={asChild ? undefined : "button"} className={cn(variants({ variant, size }), className)} {...props} />;
}

/** An icon button always has a name for assistive technology and a tooltip. */
export function IconButton({ label, size = "icon", variant = "ghost", ...props }: ButtonProps & { label: string }) {
  return <Button aria-label={label} title={label} size={size} variant={variant} {...props} />;
}
