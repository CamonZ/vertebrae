import { useEffect, useState } from "react";
import { Link } from "react-router-dom";
import { DEV_DICTATION_PATH } from "../devRoutes";
import { usePreferencesStore, ACCENTS } from "../stores/preferencesStore";
import { Chip } from "../components/atoms/Chip";
import {
  getThinkingLineRenderer,
  ThinkingLine,
  THINKING_LINE_VARIANTS,
  type ThinkingLineMode,
  type ThinkingLineStats,
} from "../components/ThinkingLine";

const THEMES = ["dark", "light", "system"] as const;
const HEIGHTS = [12, 20, 32, 48] as const;
const SPEEDS = [0.5, 1, 2] as const;
const MODES = ["thinking", "compacting", "auto"] as const;
const AUTO_PERIOD_MS = 4000;

type ModeChoice = (typeof MODES)[number];
type Variant = (typeof THINKING_LINE_VARIANTS)[number];

function useRendererStats(): ThinkingLineStats {
  const [stats, setStats] = useState(() => getThinkingLineRenderer().getStats());
  useEffect(() => {
    const id = window.setInterval(() => { setStats(getThinkingLineRenderer().getStats()); }, 500);
    return () => { window.clearInterval(id); };
  }, []);
  return stats;
}

function useAutoMode(choice: ModeChoice): ThinkingLineMode {
  const [flip, setFlip] = useState(false);
  useEffect(() => {
    if (choice !== "auto") return;
    const id = window.setInterval(() => { setFlip((f) => !f); }, AUTO_PERIOD_MS);
    return () => { window.clearInterval(id); };
  }, [choice]);
  return choice === "auto" ? (flip ? "compacting" : "thinking") : choice;
}

function ChipGroup<T extends string | number>({
  label, items, active, onSelect, format = String,
}: {
  label: string; items: readonly T[]; active: T; onSelect: (value: T) => void; format?: (value: T) => string;
}) {
  return (
    <>
      <span className="ml-3 text-secondary text-[var(--color-fg-mute)] first:ml-0">{label}</span>
      {items.map((item) => (
        <Chip key={String(item)} variant="filter" active={active === item} onClick={() => { onSelect(item); }}>
          {format(item)}
        </Chip>
      ))}
    </>
  );
}

export function ThinkingLinesGalleryPage() {
  const theme = usePreferencesStore((s) => s.theme);
  const setTheme = usePreferencesStore((s) => s.setTheme);
  const accent = usePreferencesStore((s) => s.accent);
  const setAccent = usePreferencesStore((s) => s.setAccent);
  const [modeChoice, setModeChoice] = useState<ModeChoice>("thinking");
  const [height, setHeight] = useState<(typeof HEIGHTS)[number]>(20);
  const [speed, setSpeed] = useState<(typeof SPEEDS)[number]>(1);
  const [paused, setPaused] = useState(false);
  const mode = useAutoMode(modeChoice);
  const stats = useRendererStats();

  return (
    <div className="flex h-full flex-col overflow-auto p-4">
      <div className="sticky top-0 z-10 -mx-4 -mt-4 mb-4 flex flex-wrap items-center gap-2 bg-[var(--color-bg)] px-4 py-3" role="toolbar" aria-label="Gallery controls">
        <ChipGroup label="Theme" items={THEMES} active={theme} onSelect={setTheme} />
        <ChipGroup label="Accent" items={ACCENTS.map((a) => a.value)} active={accent} onSelect={setAccent} format={(v) => ACCENTS.find((a) => a.value === v)?.label ?? v} />
        <ChipGroup label="Mode" items={MODES} active={modeChoice} onSelect={setModeChoice} format={(m) => (m === "auto" ? `auto (${mode})` : m)} />
        <ChipGroup label="Height" items={HEIGHTS} active={height} onSelect={setHeight} format={(h) => `${String(h)}px`} />
        <ChipGroup label="Speed" items={SPEEDS} active={speed} onSelect={setSpeed} format={(s) => `${String(s)}×`} />
        <Chip variant="filter" active={paused} onClick={() => { setPaused((p) => !p); }}>
          {paused ? "paused" : "pause"}
        </Chip>
        {import.meta.env.DEV && <Link className="ctl ctl-quiet" to={DEV_DICTATION_PATH}>Dictation preview</Link>}
        <span className="ml-auto font-mono text-secondary tabular-nums text-[var(--color-fg-mute)]" data-testid="thinking-lines-stats">
          {stats.fps.toFixed(0)} fps · {stats.frameMs.toFixed(2)} ms/frame CPU · {stats.drawn}/{stats.instances} drawn
        </span>
      </div>
      <div className="flex flex-col gap-6">
        {THINKING_LINE_VARIANTS.map((v, i) => (
          <VariantRow key={v.id} index={i + 1} variant={v} mode={mode} height={height} speed={speed} paused={paused} />
        ))}
      </div>
    </div>
  );
}

function VariantRow({ index, variant, mode, height, speed, paused }: {
  index: number; variant: Variant; mode: ThinkingLineMode; height: number; speed: number; paused: boolean;
}) {
  const [error, setError] = useState<string>();
  useEffect(() => {
    const id = window.setTimeout(() => { setError(getThinkingLineRenderer().getError(variant.id)); }, 300);
    return () => { window.clearTimeout(id); };
  }, [variant.id]);
  const phrase = mode === "compacting" ? variant.compactingPhrase : variant.phrase;

  return (
    <section data-testid={`thinking-line-row-${variant.id}`}>
      <div className="mb-1.5 flex items-baseline gap-2">
        <h2 className="text-content font-medium text-[var(--color-fg)]">
          <span className="mr-1.5 font-mono text-[var(--color-fg-mute)]">{String(index).padStart(2, "0")}</span>
          {variant.name}
        </h2>
        <span className="truncate text-secondary text-[var(--color-fg-mute)]">{variant.blurb}</span>
      </div>
      <div className="rounded-[var(--radius-md)] border border-[var(--color-line)] bg-[var(--color-bg-1)] px-3 py-2">
        <ThinkingLine variant={variant.id} mode={mode} speed={speed} paused={paused} text={phrase} style={{ height }} />
        <div className="mt-1 flex items-center justify-end gap-1.5 text-meta text-[var(--color-fg-mute)]">
          compact
          <span className="inline-block w-10 overflow-hidden rounded-[var(--radius-md)] bg-[var(--color-bg-2)]">
            <ThinkingLine variant={variant.id} mode={mode} speed={speed} paused={paused} text={phrase} fit={false} style={{ width: 40, height: 10 }} />
          </span>
        </div>
      </div>
      {error && <pre className="mt-1 whitespace-pre-wrap text-secondary text-[var(--color-err)]">{error}</pre>}
    </section>
  );
}
