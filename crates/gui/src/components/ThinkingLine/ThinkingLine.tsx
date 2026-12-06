import {
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  useSyncExternalStore,
  type CSSProperties,
  type RefObject,
} from "react";
import { useReducedMotion } from "../MachineDiagram/useReducedMotion";
import {
  getThinkingLineRenderer,
  type ThinkingLineHandle,
  type ThinkingLineMode,
} from "./renderer";
import type { ThinkingLineVariant } from "./shaders";
import { canvasMeasure, fitStatusText, normalizeStatusText } from "./textFit";
import { useInterfaceType } from "./useInterfaceType";

/** Left inset of the phrase, as a fraction of the line height (x0 in GLSL). */
const LEAD_FRACTION = 0.15;
/** Room kept after the phrase for the hairline, stream and strays. */
const TAIL_PX = 56;
/** The least tail a long phrase may squeeze the effect to. */
const MIN_TAIL_PX = 16;
/** Width of a line with no phrase. */
const EMPTY_WIDTH_PX = 120;

interface Layout {
  text: string;
  /** CSS-pixel width of the line box; null fills the container. */
  width: number | null;
  fontPx: number | undefined;
}

/**
 * Shader-driven thinking line. The phrase is set in the interface face at
 * the secondary text size (it follows Settings → Text size); the line sizes
 * to the phrase up to the available width, and a phrase that still does not
 * fit ends with "…" after a whole word. With `fit={false}` the line fills
 * the box given by `className`/`style` and draws the phrase as texture.
 *
 * The line is decorative (aria-hidden): callers own the status semantics.
 * Without WebGL2 (or while the GPU context is lost) it falls back to static
 * content in the same box so the waiting state stays visible: the fitted
 * phrase, or a hairline when `fallback="hairline"` or there is no text.
 */
export function ThinkingLine({
  variant,
  mode = "thinking",
  speed = 1,
  paused = false,
  text,
  fit = true,
  fallback = "text",
  className,
  style,
}: {
  variant: ThinkingLineVariant;
  mode?: ThinkingLineMode;
  speed?: number;
  paused?: boolean;
  /** Status phrase drawn in the line. */
  text?: string;
  /** Size the line to its phrase and fit the phrase at a word boundary. */
  fit?: boolean;
  /** What to show when the shader can't draw; "hairline" suits tiny boxes. */
  fallback?: "text" | "hairline";
  className?: string;
  style?: CSSProperties;
}) {
  const boxRef = useRef<HTMLSpanElement>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const handleRef = useRef<ThinkingLineHandle | null>(null);
  const reducedMotion = useReducedMotion();
  const renderer = getThinkingLineRenderer();
  const available = useSyncExternalStore(renderer.subscribe, () =>
    renderer.isAvailable(variant)
  );
  const layout = useFittedLayout(boxRef, text, fit);
  const animate = !paused && !reducedMotion;
  const options = {
    variant,
    mode,
    speed,
    animate,
    text: layout.text,
    fontPx: layout.fontPx,
  };
  const optionsRef = useRef(options);
  optionsRef.current = options;

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const handle = renderer.attach(canvas, optionsRef.current);
    handleRef.current = handle;

    const measure = () =>
      handle.resize(canvas.clientWidth, canvas.clientHeight);
    measure();
    const resizeObserver =
      typeof ResizeObserver === "undefined"
        ? null
        : new ResizeObserver(measure);
    resizeObserver?.observe(canvas);
    const intersectionObserver =
      typeof IntersectionObserver === "undefined"
        ? null
        : new IntersectionObserver((entries) => {
            for (const entry of entries)
              handle.setVisible(entry.isIntersecting);
          });
    intersectionObserver?.observe(canvas);

    return () => {
      resizeObserver?.disconnect();
      intersectionObserver?.disconnect();
      handle.dispose();
      handleRef.current = null;
    };
    // re-attach when the canvas comes back after a fallback
  }, [renderer, available]);

  const fittedText = layout.text;
  const fontPx = layout.fontPx;
  useEffect(() => {
    handleRef.current?.update({
      variant,
      mode,
      speed,
      animate,
      text: fittedText,
      fontPx,
    });
  }, [variant, mode, speed, animate, fittedText, fontPx]);

  const lineStyle: CSSProperties = fit
    ? { width: layout.width ?? "100%", height: "100%", flexShrink: 0 }
    : { width: "100%", height: "100%" };

  return (
    <>
      <span
        ref={boxRef}
        className={`flex min-w-0 items-center ${fit ? "text-secondary" : ""} ${className ?? ""}`}
        style={{ width: "100%", ...style }}
        data-testid={available ? "thinking-line-box" : "thinking-line-fallback"}
        data-variant={available ? undefined : variant}
        data-mode={available ? undefined : mode}
        aria-hidden="true"
      >
        {available ? (
          <canvas
            ref={canvasRef}
            style={{ display: "block", ...lineStyle }}
            data-testid="thinking-line"
            data-variant={variant}
            data-mode={mode}
          />
        ) : fallback === "text" && layout.text ? (
          <span className="overflow-hidden whitespace-nowrap text-secondary text-[var(--color-fg-mute)]">
            {layout.text}
          </span>
        ) : (
          <span className="h-px w-full bg-[var(--color-accent)] opacity-60" />
        )}
      </span>
      {available && text && <span className="sr-only">{text}</span>}
    </>
  );
}

/**
 * Fits `text` to the box's width in its computed font and works out the line
 * width. Re-measures when the box resizes or the interface face or text size
 * changes. Without `fit` the text is only normalised.
 */
function useFittedLayout(
  boxRef: RefObject<HTMLSpanElement | null>,
  text: string | undefined,
  fit: boolean
): Layout {
  const typeKey = useInterfaceType();
  const normalized = normalizeStatusText(text ?? "");
  const [box, setBox] = useState<{
    width: number;
    height: number;
    fontPx: number;
    family: string;
  } | null>(null);

  useLayoutEffect(() => {
    const el = boxRef.current;
    if (!el || !fit) return;
    const read = () => {
      const computed = getComputedStyle(el);
      const fontPx = Number.parseFloat(computed.fontSize);
      const family =
        getComputedStyle(document.documentElement)
          .getPropertyValue("--font-sans")
          .trim() || "sans-serif";
      const next = {
        width: el.clientWidth,
        height: el.clientHeight,
        fontPx: Number.isFinite(fontPx) && fontPx > 0 ? fontPx : 13,
        family,
      };
      setBox((prev) =>
        prev &&
        prev.width === next.width &&
        prev.height === next.height &&
        prev.fontPx === next.fontPx &&
        prev.family === next.family
          ? prev
          : next
      );
    };
    read();
    if (typeof ResizeObserver === "undefined") return;
    // the box fills its container; only the canvas inside is sized here
    const observer = new ResizeObserver(read);
    observer.observe(el);
    return () => observer.disconnect();
  }, [boxRef, fit, typeKey]);

  if (!fit || !box)
    return { text: normalized, width: null, fontPx: box?.fontPx };
  const measure = canvasMeasure(
    `400 ${box.fontPx}px ${box.family}`,
    box.fontPx
  );
  const availableWidth = box.width;
  if (availableWidth <= 0)
    return { text: normalized, width: null, fontPx: box.fontPx };
  const lead = LEAD_FRACTION * box.height;
  const fitted = fitStatusText(
    normalized,
    availableWidth - lead - MIN_TAIL_PX,
    measure
  );
  const natural = fitted ? lead + measure(fitted) + TAIL_PX : EMPTY_WIDTH_PX;
  return {
    text: fitted,
    width: Math.min(availableWidth, Math.ceil(natural)),
    fontPx: box.fontPx,
  };
}
