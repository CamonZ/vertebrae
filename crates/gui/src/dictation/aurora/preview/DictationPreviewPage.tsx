import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from "react";
import { flushSync } from "react-dom";
import { useSearchParams } from "react-router-dom";
import { Chip } from "../../../components/atoms/Chip";
import { ChatInput } from "../../../components/ChatInput";
import { DictationStage } from "../../../components/ChatWindow/DictationStage";
import { getThinkingLineRenderer, ThinkingLine } from "../../../components/ThinkingLine";
import { useIsLightTheme } from "../../../hooks/useTheme";
import { clearAppearancePreview, useAppearancePreview } from "../../../stores/appearancePreview";
import { ACCENTS, usePreferencesStore } from "../../../stores/preferencesStore";
import type { VoiceSource } from "../../voiceFeed";
import type { AuroraClock } from "../AuroraWords";
import { accentPalette, ORIGINAL_PALETTE, type Palette } from "../palette";
import type { AuroraOptions } from "../scene";
import { AURORA, type AuroraTuning } from "../tuning";
import { lengthOf, MOMENTS, SCRIPTS, shownAt, VOICES, type ScriptName, type Shown } from "./script";
import "../../../components/ChatWindow/dictation.css";

const STEP = 1 / 60;
const SLIDERS = [
  { key: "density", min: 0.5, max: 2 },
  { key: "glow", min: 0, max: 2 },
  { key: "smoothing", min: 0, max: 1 },
] as const;
const COLOR_NAMES = ["Foot", "Body", "Crest", "Loose grain"];

interface Look { script: ScriptName; width: number; seed: number; tuning: AuroraTuning }

/**
 * The composer during a dictation, without a microphone: recorded voices and
 * scripted previews through the production stage and renderer. Time is counted
 * in steps, so a moment looks the same however it was reached. The address can
 * name a `moment`, or a `script` and `at`, a `seed`, a `width` and the
 * `colors=original`. No control here changes a setting of the app.
 */
export function DictationPreviewPage() {
  const [params] = useSearchParams();
  const moment = Object.entries(MOMENTS).find(([name]) => name === params.get("moment"))?.[1];
  const asked = params.get("script") ?? "";
  const [look, setLook] = useState<Look>(() => ({
    script: moment?.script ?? (asked in SCRIPTS ? (asked as ScriptName) : "english"),
    width: Number(params.get("width") ?? 460),
    seed: Number(params.get("seed") ?? 7),
    tuning: { ...AURORA, colors: params.get("colors") === "original" ? ORIGINAL_PALETTE : AURORA.colors },
  }));
  const [at, setAt] = useState(moment?.at ?? Number(params.get("at") ?? 0));
  const [playing, setPlaying] = useState(false);
  const change = (next: Partial<Look>) => { setLook((now) => ({ ...now, ...next })); };
  const tune = (next: Partial<AuroraTuning>) => { change({ tuning: { ...look.tuning, ...next } }); };
  const length = lengthOf(SCRIPTS[look.script]);
  /** Playing again after the end starts over. */
  const [take, setTake] = useState(0);
  const play = () => {
    if (!playing && at >= length) {
      setTake(take + 1);
      setAt(0);
    }
    setPlaying(!playing);
  };
  const { colors } = look.tuning;
  const renderer = getThinkingLineRenderer();
  const followed = accentPalette(useSyncExternalStore(renderer.subscribe, renderer.getTheme));
  const palette = colors === "accent" ? followed : colors;

  return (
    <div className="flex h-full flex-col gap-4 overflow-auto p-4">
      <div className="flex flex-wrap items-center gap-2 text-secondary" role="toolbar" aria-label="Preview controls">
        <Chip variant="filter" active={playing} onClick={play}>{playing ? "Pause" : "Play"}</Chip>
        <label className="flex items-center gap-2">
          <input type="range" min={0} max={length} step={STEP} value={at} onChange={(event) => { setPlaying(false); setAt(Number(event.target.value)); }} />
          {at.toFixed(2)} s
        </label>
        {Object.entries(MOMENTS).map(([name, to]) => (
          <Chip
            key={name}
            variant="filter"
            active={to.script === look.script && to.at === at}
            onClick={() => { setPlaying(false); change({ script: to.script }); setAt(to.at); }}
          >
            {name}
          </Chip>
        ))}
      </div>
      <AppearanceControls />
      <div className="flex flex-wrap items-center gap-4 text-secondary">
        <Chip variant="filter" active={colors === "accent"} onClick={() => { tune({ colors: "accent" }); }}>App accent</Chip>
        <Chip variant="filter" active={colors === ORIGINAL_PALETTE} onClick={() => { tune({ colors: ORIGINAL_PALETTE }); }}>Original Aurora</Chip>
        {palette.map((color, index) => (
          <label key={COLOR_NAMES[index]} className="flex items-center gap-1">
            {COLOR_NAMES[index]}
            <input
              type="color"
              value={color}
              onChange={(event) => {
                tune({ colors: palette.map((old, place) => (place === index ? event.target.value : old)) as unknown as Palette });
              }}
            />
          </label>
        ))}
        {SLIDERS.map(({ key, min, max }) => (
          <label key={key} className="flex items-center gap-1">
            {key}
            <input type="range" min={min} max={max} step={0.05} value={look.tuning[key]} onChange={(event) => { tune({ [key]: Number(event.target.value) }); }} />
          </label>
        ))}
        <label className="flex items-center gap-1">
          width
          <input type="range" min={260} max={820} value={look.width} onChange={(event) => { change({ width: Number(event.target.value) }); }} />
        </label>
        <Rate />
      </div>
      <Player
        // Another look starts over, and catches up with the time.
        key={JSON.stringify([take, look.script, look.seed, look.tuning])}
        look={look}
        at={at}
        playing={playing}
        onTime={(time) => {
          setAt(Math.min(time, length));
          if (time >= length) setPlaying(false);
        }}
      />
    </div>
  );
}

/** Theme and accent for as long as the page is open, or until a setting changes. */
function AppearanceControls() {
  const theme = usePreferencesStore((state) => state.theme);
  const chosen = usePreferencesStore((state) => state.accent);
  const preview = useAppearancePreview();
  const shown = useIsLightTheme() ? "light" : "dark";
  useEffect(() => clearAppearancePreview, [theme, chosen]);
  return (
    <div className="flex flex-wrap items-center gap-2 text-secondary" role="toolbar" aria-label="Preview appearance">
      <Chip variant="filter" active={!preview.theme && !preview.accent} onClick={clearAppearancePreview}>App settings</Chip>
      {(["dark", "light"] as const).map((name) => (
        <Chip key={name} variant="filter" active={shown === name} onClick={() => { useAppearancePreview.setState({ theme: name }); }}>{name}</Chip>
      ))}
      {ACCENTS.map(({ value, label }) => (
        <Chip key={value} variant="filter" active={(preview.accent ?? chosen) === value} onClick={() => { useAppearancePreview.setState({ accent: value }); }}>{label}</Chip>
      ))}
    </div>
  );
}

function Rate() {
  const [stats, setStats] = useState(() => getThinkingLineRenderer().getStats());
  useEffect(() => {
    const timer = setInterval(() => { setStats(getThinkingLineRenderer().getStats()); }, 500);
    return () => { clearInterval(timer); };
  }, []);
  return <span className="tabular-nums" data-testid="preview-rate">{stats.fps.toFixed(0)} fps · {stats.frameMs.toFixed(2)} ms</span>;
}

function Player({ look, at, playing, onTime }: { look: Look; at: number; playing: boolean; onTime: (time: number) => void }) {
  const script = SCRIPTS[look.script];
  /** A run goes only forward, so an earlier time needs a new one. */
  const [run, setRun] = useState(0);
  const [shown, setShown] = useState<Shown>(() => shownAt(script, 0));
  const [ready, setReady] = useState(false);
  const steps = useRef(0);
  const clock = useRef<AuroraClock>(null);
  const hear = useRef<Parameters<VoiceSource>[0] | null>(null);
  const [voice] = useState<VoiceSource>(() => (listener: Parameters<VoiceSource>[0]) => {
    hear.current = listener;
    return () => { hear.current = null; };
  });
  const [options] = useState<AuroraOptions>(() => ({ manual: true, seed: look.seed, tuning: look.tuning }));

  const reach = useCallback((time: number) => {
    const target = Math.round(time / STEP);
    while (steps.current < target) {
      const before = shownAt(script, steps.current * STEP);
      steps.current += 1;
      const now = steps.current * STEP;
      const next = shownAt(script, now);
      if (JSON.stringify(before) !== JSON.stringify(next)) flushSync(() => { setShown(next); });
      if (steps.current % 2 === 0) {
        const frame = VOICES[script.voice].at(steps.current / 2 - 1);
        if (frame) hear.current?.(frame);
      }
      clock.current?.advance(STEP);
    }
  }, [script]);

  useEffect(() => {
    if (playing) return;
    setReady(false);
    if (Math.round(at / STEP) < steps.current) {
      steps.current = 0;
      setShown(shownAt(script, 0));
      setRun((runs) => runs + 1);
    }
    const left = new AbortController();
    // The words must be measured in their own typeface.
    void document.fonts.ready.then(() => {
      if (left.signal.aborted) return;
      reach(at);
      requestAnimationFrame(() => requestAnimationFrame(() => { if (!left.signal.aborted) setReady(true); }));
    });
    return () => { left.abort(); };
  }, [at, playing, reach, script]);

  const report = useRef(onTime);
  report.current = onTime;
  useEffect(() => {
    if (!playing) return;
    const started = performance.now() - steps.current * STEP * 1000;
    let frame = requestAnimationFrame(function play() {
      const time = (performance.now() - started) / 1000;
      reach(time);
      report.current(time);
      frame = requestAnimationFrame(play);
    });
    return () => { cancelAnimationFrame(frame); };
  }, [playing, reach]);

  return (
    <div className="flex flex-col gap-2" style={{ width: look.width }} data-testid="preview-frame" data-ready={ready || undefined}>
      <ThinkingLine variant="shimmer" text="Thinking…" paused={!playing} style={{ height: 20 }} />
      <ChatInput
        value={shown.draft}
        onChange={() => undefined}
        onSubmit={() => undefined}
        placeholder="Message"
        stage={shown.phase && (
          <DictationStage
            key={run}
            phase={shown.phase}
            preview={shown.preview}
            elapsed={shown.elapsed}
            draftEmpty={shown.draft === ""}
            voice={shown.phase === "recording" ? voice : null}
            onStop={() => undefined}
            onCancel={() => undefined}
            aurora={options}
            clock={clock}
          />
        )}
        footerRight={<span />}
      />
    </div>
  );
}
