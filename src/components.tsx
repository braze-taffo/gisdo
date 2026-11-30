import { memo } from "react";
import type { ButtonHTMLAttributes, HTMLAttributes, ReactNode } from "react";
import * as SwitchPrimitive from "@radix-ui/react-switch";
import * as TooltipPrimitive from "@radix-ui/react-tooltip";
import { cva } from "class-variance-authority";
import ReactMarkdown from "react-markdown";
import remarkGfm from "remark-gfm";
import { Check, CircleAlert, Info, LoaderCircle, TriangleAlert } from "lucide-react";
import { cn } from "./lib";
import type { TaskStatus, UiMessage, WorkerState } from "./types";

export const buttonVariants = cva(
  "inline-flex items-center justify-center gap-2 rounded-xl font-semibold transition duration-150 focus:outline-none focus-visible:ring-[3px] focus-visible:ring-accent/25 disabled:pointer-events-none disabled:opacity-45",
  {
    variants: {
      variant: {
        primary: "bg-accent text-accent-fg hover:bg-accent-hover active:translate-y-px shadow-sm",
        ghost: "border border-line bg-surface text-fg hover:border-line-strong hover:bg-surface-3 active:translate-y-px",
        outline: "border border-accent/40 text-accent hover:bg-accent/10",
        danger: "border border-danger/40 bg-danger-subtle text-danger hover:border-danger/70",
      },
      size: {
        md: "h-9 px-4 text-sm",
        sm: "h-8 px-3 text-xs",
        icon: "h-9 w-9 p-0",
      },
    },
    defaultVariants: { variant: "primary", size: "md" },
  },
);

export function Button({ className, variant, size, ...props }: ButtonHTMLAttributes<HTMLButtonElement> & { variant?: "primary" | "ghost" | "outline" | "danger"; size?: "md" | "sm" | "icon" }) {
  return <button className={cn(buttonVariants({ variant, size }), className)} {...props} />;
}

export function GhostButton({ className, ...props }: ButtonHTMLAttributes<HTMLButtonElement>) {
  return <Button variant="ghost" className={className} {...props} />;
}

export function Card({ className, ...props }: HTMLAttributes<HTMLDivElement>) {
  return <div className={cn("rounded-2xl border border-line bg-surface shadow-sm", className)} {...props} />;
}

export function Kicker({ children }: { children: ReactNode }) {
  return <div className="mb-2 text-[11px] font-semibold uppercase tracking-[.16em] text-accent">{children}</div>;
}

export function Alert({ tone = "error", children, className }: { tone?: "error" | "warning" | "info"; children: ReactNode; className?: string }) {
  const Icon = tone === "error" ? CircleAlert : tone === "warning" ? TriangleAlert : Info;
  return (
    <div role="alert" className={cn("flex items-start gap-2.5 rounded-xl border px-3.5 py-3 text-xs leading-6", tone === "error" && "border-danger/30 bg-danger-subtle text-danger", tone === "warning" && "border-warning/30 bg-warning-subtle text-warning", tone === "info" && "border-line bg-surface-3 text-fg-2", className)}>
      <Icon className="mt-0.5 h-4 w-4 shrink-0" />
      <div className="min-w-0 break-words">{children}</div>
    </div>
  );
}

export function StatusPill({ tone, children, className }: { tone: "success" | "warning" | "danger" | "neutral"; children: ReactNode; className?: string }) {
  return (
    <span className={cn("inline-flex items-center gap-1.5 rounded-full px-2.5 py-1 text-[11px] font-medium", tone === "success" && "bg-success-subtle text-success", tone === "warning" && "bg-warning-subtle text-warning", tone === "danger" && "bg-danger-subtle text-danger", tone === "neutral" && "border border-line bg-surface-3 text-fg-2", className)}>
      {children}
    </span>
  );
}

export function Skeleton({ className }: { className?: string }) {
  return <div className={cn("animate-pulse rounded-xl bg-fg/[.07]", className)} />;
}

export function EmptyState({ icon, title, hint, className }: { icon?: ReactNode; title: ReactNode; hint?: ReactNode; className?: string }) {
  return (
    <div className={cn("grid place-items-center rounded-2xl border border-dashed border-line px-6 py-12 text-center", className)}>
      <div>
        {icon && <div className="mx-auto mb-3 grid h-11 w-11 place-items-center rounded-xl bg-surface-3 text-fg-3">{icon}</div>}
        <div className="text-sm font-medium text-fg-2">{title}</div>
        {hint && <div className="mt-1.5 text-xs leading-6 text-fg-3">{hint}</div>}
      </div>
    </div>
  );
}

export function Switch({ checked, onCheckedChange, className }: { checked: boolean; onCheckedChange: (checked: boolean) => void; className?: string }) {
  return (
    <SwitchPrimitive.Root checked={checked} onCheckedChange={onCheckedChange} className={cn("relative h-6 w-11 shrink-0 cursor-pointer rounded-full border border-transparent bg-line-strong transition focus:outline-none focus-visible:ring-[3px] focus-visible:ring-accent/25 data-[state=checked]:bg-accent", className)}>
      <SwitchPrimitive.Thumb className="block h-[18px] w-[18px] translate-x-[3px] rounded-full bg-white shadow transition-transform duration-150 will-change-transform data-[state=checked]:translate-x-[24px]" />
    </SwitchPrimitive.Root>
  );
}

export function Hint({ label, children, side = "right" }: { label: string; children: ReactNode; side?: "top" | "right" | "bottom" | "left" }) {
  return (
    <TooltipPrimitive.Root>
      <TooltipPrimitive.Trigger asChild>{children}</TooltipPrimitive.Trigger>
      <TooltipPrimitive.Portal>
        <TooltipPrimitive.Content side={side} sideOffset={6} className="z-50 rounded-lg border border-line bg-surface px-2.5 py-1.5 text-xs text-fg shadow-md">
          {label}
        </TooltipPrimitive.Content>
      </TooltipPrimitive.Portal>
    </TooltipPrimitive.Root>
  );
}

const WORKER_STATUS_LABEL: Record<WorkerState, string> = {
  ready: "就绪",
  busy: "运行中",
  starting: "启动中",
  recycling: "回收中",
  failed: "异常",
  stopped: "未启动",
};

export function WorkerChip({ label, status }: { label: string; status: WorkerState }) {
  const ready = status === "ready";
  const busy = status === "busy" || status === "starting" || status === "recycling";
  const failed = status === "failed";
  const dot = ready
    ? "bg-success"
    : busy
      ? "animate-pulse bg-warning"
      : failed
        ? "bg-danger"
        : "bg-fg-3";
  return (
    <div className="flex items-center gap-2 rounded-full border border-line bg-surface px-3 py-1.5 text-xs">
      <span className={cn("h-1.5 w-1.5 rounded-full", dot)} />
      <span className="font-medium text-fg">{label}</span>
      <span className="text-fg-3">{WORKER_STATUS_LABEL[status] ?? status}</span>
    </div>
  );
}

export function StatusIcon({ status }: { status: TaskStatus }) {
  if (status === "completed") return <Check className="h-4 w-4 text-success" />;
  if (["failed", "uncertain", "cancelled"].includes(status)) return <CircleAlert className="h-4 w-4 text-danger" />;
  return <LoaderCircle className="h-4 w-4 animate-spin text-accent" />;
}

const MARKDOWN_COMPONENTS = {
  table: ({ children, ...props }: HTMLAttributes<HTMLTableElement>) => (
    <div className="my-4 w-full overflow-x-auto rounded-xl">
      <table {...props}>{children}</table>
    </div>
  ),
};

/** memo:流式期间每 token 触发的是目标消息的重建,历史消息不重跑 Markdown 解析。 */
export const MarkdownMessage = memo(function MarkdownMessage({ message }: { message: UiMessage }) {
  if (message.role === "user") {
    return (
      <div className="ml-auto max-w-[78%] animate-fade-up whitespace-pre-wrap break-words rounded-2xl rounded-br-md border border-line/70 bg-surface-3 px-4 py-3 text-[15px] leading-7 text-fg">
        {message.content}
      </div>
    );
  }
  return (
    <div className="markdown-body min-w-0 max-w-[880px] animate-fade-up break-words text-[15px] leading-7">
      {/* The content has exactly one presentation path: rendered Markdown. */}
      <ReactMarkdown remarkPlugins={[remarkGfm]} components={MARKDOWN_COMPONENTS}>
        {message.content}
      </ReactMarkdown>
      {message.streaming && (
        <span aria-label="streaming" className="ml-1 inline-block h-4 w-1 animate-pulseSoft rounded bg-accent align-middle" />
      )}
    </div>
  );
});
