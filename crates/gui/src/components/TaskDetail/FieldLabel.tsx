export function FieldLabel({ children, meta }: { children: string; meta?: string | undefined }) {
  return (
    <div className="flex items-baseline gap-2">
      <h4 className="text-secondary font-normal text-[var(--color-fg-mute)]">{children}</h4>
      {meta && <span className="font-mono text-meta text-[var(--color-fg-faint)]">{meta}</span>}
    </div>
  );
}

export function GroupLabel({ children, count = 0 }: { children: string; count?: number }) {
  return (
    <span className="flex items-baseline gap-2 text-secondary font-normal">
      {children}
      {count > 0 && <span className="font-mono text-meta text-[var(--color-fg-faint)]">{count}</span>}
    </span>
  );
}
