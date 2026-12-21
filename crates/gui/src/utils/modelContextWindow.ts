const MODEL_CONTEXT_WINDOW: readonly [string, number][] = [
  ["fable-5-2", 1_000_000],
  ["fable-5.2", 1_000_000],
  ["opus-5-6", 1_000_000],
  ["opus-5.6", 1_000_000],
  ["opus-5-5", 1_000_000],
  ["opus-5.5", 1_000_000],
  ["opus-4-8", 1_000_000],
  ["opus-4.8", 1_000_000],
  ["opus-4-7", 1_000_000],
  ["opus-4.7", 1_000_000],
  ["sonnet-4-6", 600_000],
  ["sonnet-4.6", 600_000],
  ["sonnet-5-6", 1_000_000],
  ["sonnet-5.6", 1_000_000],
  ["sonnet-5-5", 1_000_000],
  ["sonnet-5.5", 1_000_000],
  ["haiku-4-5", 200_000],
  ["haiku-4.5", 200_000],
  ["haiku-5-5", 1_000_000],
  ["haiku-5.5", 1_000_000],
];

export function resolveContextWindow(model: string | undefined, fallback: number | undefined): number | undefined {
  if (!model) return fallback;
  const lower = model.toLowerCase();
  return MODEL_CONTEXT_WINDOW.find(([pattern]) => lower.includes(pattern))?.[1] ?? fallback;
}

export function formatTokenCount(n: number): string {
  if (n >= 1_000_000) {
    const m = n / 1_000_000;
    return m >= 10 || Number.isInteger(m) ? `${String(Math.round(m))}M` : `${m.toFixed(1)}M`;
  }
  return n >= 1_000 ? `${String(Math.round(n / 1_000))}k` : String(n);
}

export type UtilizationLevel = "ok" | "warn" | "danger";

export function utilizationLevel(used: number, max: number): UtilizationLevel {
  if (max <= 0) return "ok";
  const pct = used / max;
  return pct >= 0.9 ? "danger" : pct >= 0.7 ? "warn" : "ok";
}
