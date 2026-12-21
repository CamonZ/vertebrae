import { isActivationKey, keyboardFocus } from "../interaction";
import { SvgText } from "../SvgText";
import type { DiagramRegion } from "./compile";
import {
  REGION_COUNT_SIZE,
  REGION_LABEL_SIZE,
  REGION_NAME,
  regionLabelAt,
  regionCountAt,
} from "./extent";
import { textWidth } from "./measure";
import {
  countDescription,
  countTitles,
  type FlowPresentation,
} from "./presentation";

export function LiveCount({
  count,
  x,
  y,
}: {
  count?: { total: number; running: number };
  x: number;
  y: number;
}) {
  if (!count || (count.total <= 0 && count.running <= 0)) return null;
  return (
    <g className="md-live-count" aria-hidden="true">
      {/* One titled group per value, like the Map canvas's separate chips. */}
      {countTitles(count).map((title) => (
        <g key={title}>
          <title>{title}</title>
        </g>
      ))}
      <SvgText
        x={x}
        y={y}
        size={REGION_COUNT_SIZE}
        runs={[
          [`${count.total} parked`, 600, "ink"],
          ...(count.running > 0
            ? [[` · ${count.running} active`, 600, "green"] as const]
            : []),
        ]}
      />
    </g>
  );
}

/** Room the name's hit target (and its focus ring) leaves after the text. */
const HIT_PAD = 8;

/** The name's hit target stays inside the region's name lane, above its tone. */
export function RegionHeader({
  region: g,
  presentation: p,
}: {
  region: DiagramRegion;
  presentation: FlowPresentation;
}) {
  const interactive = !!p.onActivateRegion;
  const count = p.counts?.get(g.id);
  const [labelX, labelY] = regionLabelAt(g);
  const [countX, countY] = regionCountAt(g);
  const countWidth = count
    ? textWidth(
        `${count.total} parked · ${count.running} active`,
        REGION_COUNT_SIZE
      )
    : 0;
  return (
    <g
      className="md-region-header"
      data-region-header={g.id}
      data-testid={p.testIds?.get(g.id)}
      role={interactive ? "button" : undefined}
      tabIndex={interactive ? 0 : undefined}
      aria-label={[g.label ?? g.id, countDescription(count)]
        .filter(Boolean)
        .join(". ")}
      aria-pressed={interactive ? !!p.selected?.has(g.id) : undefined}
      data-selected={p.selected?.has(g.id) || undefined}
      onClick={() => p.onActivateRegion?.(g.id)}
      onKeyDown={(e) => {
        if (e.target !== e.currentTarget || !isActivationKey(e.key)) return;
        e.preventDefault();
        e.stopPropagation();
        p.onActivateRegion?.(g.id);
      }}
      onMouseEnter={() => p.onHoverRegion?.(g.id)}
      onMouseLeave={() => p.onHoverRegion?.(null)}
      onFocus={(e) => {
        if (keyboardFocus(e.currentTarget)) p.onFocusRegion?.(g.id);
      }}
      onBlur={() => p.onFocusRegion?.(null)}
    >
      <rect
        className="md-header-hit"
        x={g.x}
        y={g.y + 2}
        width={Math.min(
          g.width,
          labelX -
            g.x +
            Math.max(textWidth(g.label ?? "", REGION_LABEL_SIZE), countWidth) +
            HIT_PAD
        )}
        height={REGION_NAME - 4}
        rx={8}
      />
      <SvgText
        x={labelX}
        y={labelY}
        size={REGION_LABEL_SIZE}
        runs={[[g.label ?? "", 600, "ink"]]}
      />
      {g.liveHeader && <LiveCount count={count} x={countX} y={countY} />}
    </g>
  );
}
