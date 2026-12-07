import {
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type CSSProperties,
  type KeyboardEvent,
  type ReactNode,
} from "react";
import { createPortal } from "react-dom";
import type { ProbeScope, Signal } from "../../../../bindings";
import { reviewEntry, SCOPE_NAMES, type ReviewEntry } from "./probeCatalog";
import "./signals.css";

const HOVER_OPEN_MS = 400;
const HOVER_CLOSE_MS = 150;
const HINT_WIDTH = 320;
const LIST_WIDTH = 360;
const MARGIN = 8;

const BANDS = ["strong", "moderate"] as const;
const BAND_NAMES = { moderate: "Moderate", strong: "Strong" } as const;

/** Hover previews the panel; activating its trigger pins it with its actions. */
type Open = "hover" | "pinned" | null;

type DigDeeper = (entry: ReviewEntry, signal: Signal) => void;

/** What a signal's scope covers, in the hint's words. */
function scopePhrase(scope: ProbeScope): string {
  // A file signal reads all of the file, not only what this change touched.
  return scope === "file"
    ? "the whole file, including code this change did not touch"
    : `this ${SCOPE_NAMES[scope]}`;
}

/**
 * A panel floating over the page from its trigger: it never moves the
 * layout under it. Hover previews it (where `hover` is set), activating the
 * trigger pins it, and Escape, a click outside or a scroll of the page
 * closes it. `layoutKey` re-fits it to the viewport when its content grows.
 */
function usePopover(width: number, hover: boolean, layoutKey?: unknown) {
  const [open, setOpen] = useState<Open>(null);
  const [anchor, setAnchor] = useState<DOMRect | null>(null);
  const [top, setTop] = useState<number | null>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const panel = useRef<HTMLDivElement>(null);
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
    const inside = (event: Event) => {
      const path = event.composedPath();
      return (
        (!!trigger.current && path.includes(trigger.current)) ||
        (!!panel.current && path.includes(panel.current))
      );
    };
    const outside = (event: Event) => {
      if (!inside(event)) setOpen(null);
    };
    // The panel scrolls its own overflow; only the page moving closes it.
    const scrolled = (event: Event) => {
      if (!panel.current?.contains(event.target as Node)) setOpen(null);
    };
    const dismiss = () => setOpen(null);
    document.addEventListener("mousedown", outside);
    window.addEventListener("scroll", scrolled, true);
    window.addEventListener("resize", dismiss);
    return () => {
      document.removeEventListener("mousedown", outside);
      window.removeEventListener("scroll", scrolled, true);
      window.removeEventListener("resize", dismiss);
    };
  }, [open]);

  // A pinned panel takes the focus so its actions are next in tab order.
  useLayoutEffect(() => {
    if (open === "pinned") panel.current?.focus();
  }, [open]);

  // Flip or clamp the panel vertically so it stays inside the viewport.
  useLayoutEffect(() => {
    if (!open || !anchor) {
      setTop(null);
      return;
    }
    const height = panel.current?.getBoundingClientRect().height ?? 0;
    const below = anchor.bottom + 4;
    if (height > 0 && below + height > window.innerHeight - MARGIN) {
      const above = anchor.top - 4 - height;
      setTop(
        above >= MARGIN
          ? above
          : Math.max(MARGIN, window.innerHeight - height - MARGIN)
      );
    } else {
      setTop(below);
    }
  }, [open, anchor, layoutKey]);

  const onKeyDown = (event: KeyboardEvent) => {
    // Keep the diff's line cursor from also acting on these keys.
    if (["Enter", " ", "Escape"].includes(event.key)) event.stopPropagation();
    if (event.key === "Escape" && open) {
      event.preventDefault();
      close(true);
    }
  };

  const style: CSSProperties | undefined = anchor
    ? {
        top: top ?? anchor.bottom + 4,
        left: Math.max(
          MARGIN,
          Math.min(anchor.left, window.innerWidth - width - MARGIN)
        ),
        width,
      }
    : undefined;

  return {
    close,
    triggerProps: {
      ref: trigger,
      "aria-haspopup": "dialog" as const,
      "aria-expanded": open === "pinned",
      "aria-controls": open ? id : undefined,
      onClick: () => {
        clearTimeout(timer.current);
        if (open === "pinned") return close(false);
        setAnchor(trigger.current?.getBoundingClientRect() ?? null);
        setOpen("pinned");
      },
      ...(hover
        ? {
            onMouseEnter: () => schedule("hover", HOVER_OPEN_MS),
            onMouseLeave: () => schedule(null, HOVER_CLOSE_MS),
          }
        : {}),
      onKeyDown,
    },
    /** Null while closed. */
    panelProps:
      open && style
        ? {
            ref: panel,
            id,
            role: "dialog" as const,
            tabIndex: -1,
            className: "signal-hint",
            style,
            onMouseEnter: () => clearTimeout(timer.current),
            onMouseLeave: () => {
              if (open === "hover") schedule(null, HOVER_CLOSE_MS);
            },
            onKeyDown,
            onBlur: (event: React.FocusEvent) => {
              const next = event.relatedTarget as Node | null;
              if (
                open === "pinned" &&
                next &&
                !panel.current?.contains(next) &&
                next !== trigger.current
              )
                setOpen(null);
            },
          }
        : null,
  };
}

/** Why a signal fired, how to verify it, and how to dig deeper. */
function SignalExplanation({
  entry,
  signal,
  onDigDeeper,
  onDone,
}: {
  entry: ReviewEntry;
  signal: Signal;
  onDigDeeper?: DigDeeper;
  onDone(): void;
}) {
  const { probe } = entry;
  return (
    <>
      <p>{probe.meaning}</p>
      <p className="signal-hint-heading">What to check</p>
      <ul>
        {probe.review.verify.map((check) => (
          <li key={check}>{check}</li>
        ))}
      </ul>
      <p className="signal-hint-heading">If it is real</p>
      <p>{probe.review.guidance}</p>
      {onDigDeeper && (
        <button
          type="button"
          className="signal-hint-action"
          onClick={() => {
            onDigDeeper(entry, signal);
            onDone();
          }}
        >
          Dig deeper
        </button>
      )}
    </>
  );
}

interface SignalChipProps {
  signal: Signal;
  /** Ask the discussion model to verify the signal in context. */
  onDigDeeper?: DigDeeper;
}

/**
 * One fired heuristic review signal: its label with a strength mark, and a
 * hint explaining why it fired, how to verify it and how to dig deeper.
 */
export function SignalChip({ signal, onDigDeeper }: SignalChipProps) {
  const entry = reviewEntry(signal.head, signal.probe);
  const popover = usePopover(HINT_WIDTH, true);
  if (!entry) return null;
  const { probe, scope } = entry;
  const band = BAND_NAMES[signal.band];
  return (
    <>
      <button
        {...popover.triggerProps}
        type="button"
        className="signal-chip"
        data-band={signal.band}
      >
        <span className="signal-chip-mark" aria-hidden="true" />
        {probe.label}
        <span className="sr-only">, {band.toLowerCase()} signal</span>
      </button>
      {popover.panelProps &&
        createPortal(
          <div
            {...popover.panelProps}
            aria-label={`${probe.label}: signal hint`}
          >
            <p className="signal-hint-title">{probe.label}</p>
            <p className="signal-hint-frame">
              Quick heuristic check · {band} signal · {scopePhrase(scope)}
            </p>
            <SignalExplanation
              entry={entry}
              signal={signal}
              onDigDeeper={onDigDeeper}
              onDone={() => popover.close(false)}
            />
          </div>,
          document.body
        )}
    </>
  );
}

type Fired = { signal: Signal; entry: ReviewEntry };

const keyOf = (signal: Signal) => signal.head + "/" + signal.probe;

/**
 * The signals a scope fires beyond the chips shown inline: a count that
 * opens them as a list, by strength, each explained in place.
 */
function SignalOverflow({
  fired,
  hidden,
  label,
  onDigDeeper,
}: {
  /** Every signal of the scope, strongest first. */
  fired: readonly Fired[];
  /** Those with no chip of their own. */
  hidden: readonly Fired[];
  label: string;
  onDigDeeper?: DigDeeper;
}) {
  const [explained, setExplained] = useState<string | null>(null);
  const popover = usePopover(LIST_WIDTH, false, explained);
  const counts = BANDS.flatMap((band) => {
    const count = hidden.filter(({ signal }) => signal.band === band).length;
    return count ? [`${count} ${band}`] : [];
  }).join(" · ");
  const more = hidden.length < fired.length;
  return (
    <>
      <button
        {...popover.triggerProps}
        type="button"
        className="signal-chip signal-chip-more"
        aria-label={`${more ? "and " : ""}${counts.replace(" · ", " and ")}: list ${label.toLowerCase()}`}
      >
        {more && "+"}
        {counts}
      </button>
      {popover.panelProps &&
        createPortal(
          <div {...popover.panelProps} aria-label={label}>
            <p className="signal-hint-title">{label}</p>
            <p className="signal-hint-frame">
              Quick heuristic checks, not verdicts ·{" "}
              {scopePhrase(fired[0].entry.scope)}
            </p>
            {BANDS.map((band) => {
              const group = fired.filter(({ signal }) => signal.band === band);
              if (!group.length) return null;
              return (
                <section key={band} aria-label={`${BAND_NAMES[band]} signals`}>
                  <p className="signal-hint-heading">
                    {BAND_NAMES[band]} · {group.length}
                  </p>
                  <ul className="signal-list">
                    {group.map(({ signal, entry }) => {
                      const key = keyOf(signal);
                      const open = explained === key;
                      return (
                        <li key={key}>
                          <button
                            type="button"
                            className="signal-list-item"
                            data-band={band}
                            aria-expanded={open}
                            onClick={() => setExplained(open ? null : key)}
                          >
                            <span
                              className="signal-chip-mark"
                              aria-hidden="true"
                            />
                            {entry.probe.label}
                          </button>
                          {open && (
                            <div className="signal-list-detail">
                              <SignalExplanation
                                entry={entry}
                                signal={signal}
                                onDigDeeper={onDigDeeper}
                                onDone={() => popover.close(false)}
                              />
                            </div>
                          )}
                        </li>
                      );
                    })}
                  </ul>
                </section>
              );
            })}
          </div>,
          document.body
        )}
    </>
  );
}

/**
 * Fired signals for one scope, strongest first, or nothing. Strong signals
 * get chips (up to `maxVisible`), moderate ones only up to `moderateVisible`;
 * two or more left over stay behind a count that lists them without moving
 * the layout.
 */
export function SignalChips({
  signals,
  label,
  tag,
  maxVisible = 3,
  moderateVisible = 2,
  onDigDeeper,
}: {
  signals: readonly Signal[];
  /** Accessible name of the group, such as "Function signals". */
  label: string;
  /** Visible scope the signals apply to, such as "Whole file". */
  tag?: ReactNode;
  /** Maximum chips shown; the rest are listed from a count. */
  maxVisible?: number;
  /** How many of those chips may be moderate signals. */
  moderateVisible?: number;
  onDigDeeper?: DigDeeper;
}) {
  const fired = signals.flatMap((signal): Fired[] => {
    const entry = reviewEntry(signal.head, signal.probe);
    return entry ? [{ signal, entry }] : [];
  });
  if (!fired.length) return null;
  const visible: Fired[] = [];
  let moderate = 0;
  for (const item of fired) {
    if (visible.length >= maxVisible) break;
    if (item.signal.band === "moderate" && ++moderate > moderateVisible)
      continue;
    visible.push(item);
  }
  const rest = fired.filter((item) => !visible.includes(item));
  // A count of one is no shorter than its chip.
  const hidden = rest.length === 1 ? [] : rest;
  const chips = hidden.length ? visible : fired;
  return (
    <span role="group" aria-label={label} className="signal-chips">
      {tag && <span className="signal-scope">{tag}</span>}
      {chips.map(({ signal }) => (
        <SignalChip
          key={keyOf(signal)}
          signal={signal}
          onDigDeeper={onDigDeeper}
        />
      ))}
      {hidden.length > 0 && (
        <SignalOverflow
          fired={fired}
          hidden={hidden}
          label={label}
          onDigDeeper={onDigDeeper}
        />
      )}
    </span>
  );
}
