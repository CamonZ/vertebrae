import katex from "katex";
import { useMemo, type ReactNode } from "react";
import "katex/dist/katex.min.css";
import "./markdownMath.css";
import { parseMath } from "./mathSyntax";

/** Commands KaTeX only honours for trusted input; it would print their bare names. */
const TRUSTED_COMMAND =
  /\\(?:href|url|includegraphics|html(?:Class|Id|Style|Data))(?![A-Za-z])/;

function renderTex(tex: string, display: boolean): string | null {
  if (TRUSTED_COMMAND.test(tex)) return null;
  try {
    return katex.renderToString(tex, {
      displayMode: display,
      // The MathML copy would repeat every formula in selections and quotes.
      output: "html",
      trust: false,
      strict: false,
      maxSize: 50,
    });
  } catch {
    return null;
  }
}

/**
 * Typeset math, or `fallback` when KaTeX cannot read it. Loaded on demand: the
 * KaTeX script, stylesheet and fonts only reach pages that show an equation.
 */
export default function MarkdownMath({
  source,
  fallback,
}: {
  source: string;
  fallback: ReactNode;
}) {
  const { tex, display } = useMemo(() => parseMath(source), [source]);
  const html = useMemo(() => renderTex(tex, display), [tex, display]);
  if (html === null) return fallback;
  return (
    <span
      className={
        display ? "markdown-math markdown-math--display" : "markdown-math"
      }
      role="math"
      aria-label={tex.trim()}
      // KaTeX escapes its input and `trust: false` keeps links, images and HTML out.
      dangerouslySetInnerHTML={{ __html: html }}
    />
  );
}
