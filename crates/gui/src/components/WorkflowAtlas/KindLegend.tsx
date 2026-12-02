/**
 * Step-type legend for the Workflow Atlas.
 *
 * Each swatch is driven by its `k-<kind>` carrier class (palette in
 * src/index.css). The legend covers the real backend step types only — there is
 * no synthetic entry/final kind. Render-only and stateless.
 */
import type { Kind } from "./layout/types";
import { KINDS, KIND_LABELS } from "./stepKinds";

interface KindLegendProps {
  /** Step types to list; defaults to all of them. */
  kinds?: ReadonlyArray<Kind>;
  /** Inline sits in a page's header band; otherwise a canvas footer. */
  inline?: boolean;
}

export function KindLegend({ kinds = KINDS, inline = false }: KindLegendProps) {
  const Tag = inline ? "div" : "footer";
  return (
    <Tag
      className={"uv-legend" + (inline ? " is-inline" : "")}
      aria-label="Step types"
    >
      {kinds.map((k) => (
        <span key={k} className={"lg-item k-" + k}>
          <span className="sw" />
          {KIND_LABELS[k]}
        </span>
      ))}
    </Tag>
  );
}
