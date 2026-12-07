import {
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type KeyboardEvent,
} from "react";
import { createPortal } from "react-dom";
import type { Signal } from "../../../../bindings";
import { reviewEntry, SCOPE_NAMES, type ReviewEntry } from "./probeCatalog";
import "./signals.css";

const HOVER_OPEN_MS = 400;
const HOVER_CLOSE_MS = 150;
const HINT_WIDTH = 320;
const MARGIN = 8;

const BAND_NAMES = { moderate: "Moderate", strong: "Strong" } as const;

/** Hover previews the hint; activating the chip pins it with its actions. */
type Open = "hover" | "pinned" | null;

interface SignalChipProps {
  signal: Signal;
  /** Ask the discussion model to verify the signal in context. */
  onDigDeeper?(entry: ReviewEntry, signal: Signal): void;
}

/**
 * One fired heuristic review signal: its label with a confidence mark, and a
 * hint explaining why it fired, how to verify it and how to dig deeper.
 */
export function SignalChip({ signal, onDigDeeper }: SignalChipProps) {
  const entry = reviewEntry(signal.head, signal.probe);
  const [open, setOpen] = useState<Open>(null);
  const [anchor, setAnchor] = useState<DOMRect | null>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const hint = useRef<HTMLDivElement>(null);
  const timer = useRef<ReturnType<typeof setTimeout>>(undefined);
  const id = useId();

  const schedule = (next: Open, delay: number) => {
    clearTimeout(timer.current);
    timer.current = setTimeout(() => {
      if (next) setAnchor(trigger.current?.getBoundingClientRect() ?? null);
      setOpen((current) => (current === "pinned" ? current : next));
    }, delay);
  };
  const close = (refocus: boolean) => {
    clearTimeout(timer.current);
    setOpen(null);
    if (refocus) trigger.current?.focus();
  };

  useEffect(() => () => clearTimeout(timer.current), []);

  useEffect(() => {
    if (!open) return;
    const outside = (event: Event) => {
      const path = event.composedPath();
      if (
        (trigger.current && path.includes(trigger.current)) ||
        (hint.current && path.includes(hint.current))
      )
        return;
      setOpen(null);
    };
    const dismiss = () => setOpen(null);
    document.addEventListener("mousedown", outside);
    window.addEventListener("scroll", dismiss, true);
    window.addEventListener("resize", dismiss);
    return () => {
      document.removeEventListener("mousedown", outside);
      window.removeEventListener("scroll", dismiss, true);
      window.removeEventListener("resize", dismiss);
    };
  }, [open]);

  // A pinned hint takes the focus so its action is next in tab order.
  useLayoutEffect(() => {
    if (open === "pinned") hint.current?.focus();
  }, [open]);

  if (!entry) return null;
  const { probe, scope } = entry;
  const band = BAND_NAMES[signal.band];
  const confidence = Math.round(signal.confidence * 100) + "%";

  const onKeyDown = (event: KeyboardEvent) => {
    // Keep the diff's line cursor from also acting on these keys.
    if (["Enter", " ", "Escape"].includes(event.key)) event.stopPropagation();
    if (event.key === "Escape" && open) {
      event.preventDefault();
      close(true);
    }
  };

  return (
    <>
      <button
        ref={trigger}
        type="button"
        className="signal-chip"
        data-band={signal.band}
        aria-haspopup="dialog"
        aria-expanded={open === "pinned"}
        aria-controls={open ? id : undefined}
        onClick={() => {
          clearTimeout(timer.current);
          if (open === "pinned") return close(false);
          setAnchor(trigger.current?.getBoundingClientRect() ?? null);
          setOpen("pinned");
        }}
        onMouseEnter={() => schedule("hover", HOVER_OPEN_MS)}
        onMouseLeave={() => schedule(null, HOVER_CLOSE_MS)}
        onKeyDown={onKeyDown}
      >
        <span className="signal-chip-mark" aria-hidden="true" />
        {probe.label}
        <span className="sr-only">, {band.toLowerCase()} signal</span>
      </button>
      {open &&
        anchor &&
        createPortal(
          <div
            ref={hint}
            id={id}
            role="dialog"
            aria-label={`${probe.label}: signal hint`}
            tabIndex={-1}
            className="signal-hint"
            style={{
              top: anchor.bottom + 4,
              left: Math.max(
                MARGIN,
                Math.min(anchor.left, window.innerWidth - HINT_WIDTH - MARGIN)
              ),
              width: HINT_WIDTH,
            }}
            onMouseEnter={() => clearTimeout(timer.current)}
            onMouseLeave={() => {
              if (open === "hover") schedule(null, HOVER_CLOSE_MS);
            }}
            onKeyDown={onKeyDown}
            onBlur={(event) => {
              const next = event.relatedTarget as Node | null;
              if (
                open === "pinned" &&
                next &&
                !hint.current?.contains(next) &&
                next !== trigger.current
              )
                setOpen(null);
            }}
          >
            <p className="signal-hint-title">{probe.label}</p>
            <p className="signal-hint-frame">
              Quick heuristic check · {band} confidence ({confidence}) · this{" "}
              {SCOPE_NAMES[scope]}
            </p>
            <p>{probe.meaning}</p>
            <p className="signal-hint-heading">What to check</p>
            <ul>
              {probe.review.verify.map((check) => (
                <li key={check}>{check}</li>
              ))}
            </ul>
            <p className="signal-hint-heading">If it is real</p>
            <p>{probe.review.guidance}</p>
            {onDigDeeper && open === "pinned" && (
              <button
                type="button"
                className="signal-hint-action"
                onClick={() => {
                  onDigDeeper(entry, signal);
                  close(false);
                }}
              >
                Dig deeper
              </button>
            )}
          </div>,
          document.body
        )}
    </>
  );
}

/** Fired signals for one scope, strongest first, or nothing. */
export function SignalChips({
  signals,
  label,
  onDigDeeper,
}: {
  signals: readonly Signal[];
  /** Accessible name of the group, such as "Function signals". */
  label: string;
  onDigDeeper?: SignalChipProps["onDigDeeper"];
}) {
  const shown = signals.filter((signal) =>
    reviewEntry(signal.head, signal.probe)
  );
  if (!shown.length) return null;
  return (
    <span role="group" aria-label={label} className="signal-chips">
      {shown.map((signal) => (
        <SignalChip
          key={signal.head + "/" + signal.probe}
          signal={signal}
          onDigDeeper={onDigDeeper}
        />
      ))}
    </span>
  );
}
