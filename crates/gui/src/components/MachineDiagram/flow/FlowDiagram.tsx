import { placedLabels } from "../partLabels";
import { memo, useMemo, useState, type ReactNode } from "react";
import { PartContext, usePart } from "../partContext";
import { countDescription, type FlowPresentation } from "./presentation";
import { LiveCount, RegionHeader } from "./RegionHeader";
import { PortMark, StageMark } from "../ChangeMark";
import { PartBox } from "../fixtures";
import {
  DiagramInteractionContext,
  type DiagramInteraction,
} from "../interaction";
import { MachineDiagram } from "../MachineDiagram";
import {
  MachineDiagramViewport,
  type FitInsets,
  type MachineDiagramViewportProps,
} from "../MachineDiagramViewport";
import { LabelLayerContext } from "../labelLayer";
import { MachinePart } from "../MachinePart";
import { Wire } from "../Rail";
import { RailCards } from "../RailCards";
import { SvgText } from "../SvgText";
import type {
  DiagramPart,
  DiagramRail,
  DiagramRegion,
  DiagramTimeline,
} from "./compile";
import { useFlowDrawings } from "./drawings";
import { WorkingPart } from "./WorkingPart";
import { useReducedMotion } from "../../../hooks/useReducedMotion";
import { hoverPreview, usePreviewClock } from "./hoverPreview";
import { DrillMark } from "./DrillMark";
import {
  CROSS_LABEL_SIZE,
  nameLabelLocal,
  regionFrame,
  regionLabelAt,
} from "./extent";
import { route, routePath } from "../route";
import { FlowBand } from "./FlowBand";
import {
  morphEase,
  morphLayers,
  partDiffers,
  railDiffers,
  type DiagramMorph,
} from "./morph";

/**
 * Smallest flow frame: room for the floating beats list and controls (the
 * statechart viewer's minimum).
 */
export const MIN_FLOW_HEIGHT = 320;

/**
 * Where a neutral part's live count sits, in part space: the legacy slot under
 * the title, or after the last always-shown line of an explicit label
 * placement (so it never sits on a placed title). When every line is a hover
 * line, the count follows them, outside the opaque plate they are drawn on.
 */
function liveCountAt(p: DiagramPart): { x: number; y: number } {
  if (!p.labels) return { x: 24, y: 75 };
  const placed = placedLabels({
    identity: p.identity,
    bb: p.bb,
    scale: p.scale,
    timeline: p.timeline,
    labels: p.labels,
    change: p.change,
    changeNote: p.changeNote,
  });
  const shown = placed.filter((l) => !l.hover);
  const lines = shown.length > 0 ? shown : placed;
  const last = lines.find((l) => l.key === "subtitle") ?? lines[0];
  if (!last) return { x: 24, y: 75 };
  return { x: (last.box.x1 + 12) / p.scale, y: last.y / p.scale };
}

/** Accessible note on a part with a drill-down. */
export const DRILL_HINT = "Opens a deeper diagram.";

export interface FlowSceneProps {
  diagram: DiagramTimeline;
  t: number;
  /** Accessible name of the picture (defaults to the arrangement). */
  label?: string;
  /** Override the prefers-reduced-motion media query. */
  reducedMotion?: boolean;
  /** Makes parts focusable/activatable and cards followable. */
  interaction?: DiagramInteraction;
  /** Optional live topology decoration; never enters compilation or layout. */
  presentation?: FlowPresentation;
  /**
   * A Before/After morph in progress: `diagram` is arriving, `morph.from`
   * leaving. Parts and rails that read the same are drawn once; marked ones
   * blend (see morph.ts). The leaving copies are hidden from assistive tech
   * and take no input.
   */
  morph?: DiagramMorph;
  /** Optional SVG foreground, in the same coordinates and interaction context. */
  children?: ReactNode;
}

export interface FlowDiagramProps extends FlowSceneProps {
  /** Embedded by default; full-page fills a sized parent without a resize grip. */
  mode?: MachineDiagramViewportProps["mode"];
  /** Defer the initial camera fit until asynchronous geometry is available. */
  ready?: boolean;
  /** See MachineDiagramViewport: a layer for floating panels. Keep stable. */
  overlayRef?: (layer: HTMLElement | null) => void;
  /** See MachineDiagramViewport: room kept clear of floating panels. */
  fitInsets?: (width: number) => FitInsets;
}

/** Compatible embedded host; full-page consumers use the same complete scene. */
export const FlowDiagram = memo(function FlowDiagram({
  mode,
  ready,
  overlayRef,
  fitInsets,
  ...scene
}: FlowDiagramProps) {
  return (
    <MachineDiagramViewport
      width={scene.diagram.width}
      height={scene.diagram.height}
      fitOnMount
      mode={mode}
      ready={ready}
      resizeLabel="Resize diagram"
      minHeight={MIN_FLOW_HEIGHT}
      overlayRef={overlayRef}
      fitInsets={fitInsets}
    >
      <FlowScene {...scene} />
    </MachineDiagramViewport>
  );
});

/**
 * A compiled flow arrangement at time `t`: regions behind everything, a wire per rail, a MachinePart per
 * part (framed by its bounding box, named above it when drawn below full
 * scale, where MachinePart hides its own title, with its port and stage
 * marks), and the rail layer's
 * travelling cards, inside the pan/zoom viewport, with the band (if any)
 * under it all. Absent parts and rails are
 * not drawn. Works
 * for any registered part kind: everything comes from the compiled timeline.
 * With `interaction`, parts take hover, focus and activation and cards can
 * be followed. Memoized: under reduced motion the clock ticks every frame
 * while `t` stays on a beat outcome, and those frames skip the diagram.
 */
export const FlowScene = memo(function FlowScene({
  diagram: d,
  t,
  label,
  reducedMotion,
  interaction,
  presentation,
  morph,
  children,
}: FlowSceneProps) {
  const [labelLayer, setLabelLayer] = useState<SVGGElement | null>(null);
  const e = morph ? morphEase(morph.progress) : undefined;
  const fromPart = new Map(morph?.from.parts.map((p) => [p.id, p]));
  const fromRail = new Map(morph?.from.rails.map((r) => [r.id, r]));
  const parts = d.parts.map((p) => ({
    p,
    from: fromPart.get(p.id),
    layers: morphLayers(p, fromPart.get(p.id), e, partDiffers),
  }));
  return (
    <LabelLayerContext.Provider value={labelLayer}>
      <DiagramInteractionContext.Provider value={interaction ?? null}>
        <MachineDiagram
          inFlow
          label={label ?? `flow · ${d.arrangement}`}
          width={d.width}
          height={d.height}
        >
          {d.regions.map((g) => (
            <g
              key={g.id}
              className="md-region"
              data-region-id={g.id}
              data-search-dim={presentation?.dimmed?.has(g.id) || undefined}
              data-traced={presentation?.traced?.has(g.id) || undefined}
            >
              <RegionFrame region={g} />
              {presentation ? (
                <RegionHeader region={g} presentation={presentation} />
              ) : (
                g.label && (
                  <SvgText
                    x={regionLabelAt(g)[0]}
                    y={regionLabelAt(g)[1]}
                    runs={[[g.label, 600, "dim"]]}
                    size={18}
                  />
                )
              )}
            </g>
          ))}
          {d.rails.map((r) => {
            const from = fromRail.get(r.id);
            const l = morphLayers(r, from, e, railDiffers);
            return (
              <Layered
                key={r.id}
                layers={l}
                to={() => <RailWire rail={r} presentation={presentation} />}
                from={() => <RailWire rail={from!} />}
              />
            );
          })}
          {parts.map(({ p, from, layers }) => (
            <Layered
              key={p.id}
              layers={layers}
              to={() => (
                <PartView
                  part={p}
                  presentation={presentation}
                  t={t}
                  arrangement={d.arrangement}
                  reducedMotion={reducedMotion}
                  markMorph={layers.morphing ? e : undefined}
                />
              )}
              from={() => (
                // The leaving copy: frozen at the toggle, no id or input.
                <DiagramInteractionContext.Provider value={null}>
                  <PartView
                    part={from!}
                    t={morph!.t}
                    arrangement={morph!.from.arrangement}
                    reducedMotion={reducedMotion}
                    leaving
                  />
                </DiagramInteractionContext.Provider>
              )}
            />
          ))}
          {parts
            .filter(({ p }) => p.scale < 1 && !p.labels)
            .map(({ p, from, layers }) => (
              <Layered
                key={`name:${p.id}`}
                layers={layers}
                to={() => <NameLabel part={p} />}
                from={() => <NameLabel part={from!} />}
              />
            ))}
          {d.band && (
            <FlowBand
              band={d.band}
              t={t}
              reducedMotion={reducedMotion}
              morph={
                morph?.from.band && e !== undefined && e < 1
                  ? { from: morph.from.band, t: morph.t, e }
                  : undefined
              }
            />
          )}
          <RailCards timeline={d.travel} t={t} reducedMotion={reducedMotion} />
          {children}
          {d.parts.some((p) => p.labels) && (
            <g ref={setLabelLayer} className="md-label-layer" />
          )}
        </MachineDiagram>
      </DiagramInteractionContext.Provider>
    </LabelLayerContext.Provider>
  );
});

/**
 * One element's morph layers: the arriving copy underneath, the leaving one
 * over it (`data-morph-from`, hidden from assistive tech). Drawn bare when
 * nothing blends, so unchanged elements render exactly as without a morph.
 */
function Layered({
  layers,
  to,
  from,
}: {
  layers: ReturnType<typeof morphLayers>;
  to: () => ReactNode;
  from: () => ReactNode;
}) {
  if (!layers.morphing) return layers.to !== undefined ? to() : null;
  return (
    <>
      {layers.to !== undefined &&
        (layers.to < 1 ? (
          <g opacity={layers.to} data-morph-to="">
            {to()}
          </g>
        ) : (
          to()
        ))}
      {layers.from !== undefined && (
        <g
          opacity={layers.from}
          data-morph-from=""
          aria-hidden
          pointerEvents="none"
        >
          {from()}
        </g>
      )}
    </>
  );
}

function RailWire({
  rail: r,
  presentation,
}: {
  rail: DiagramRail;
  presentation?: FlowPresentation;
}) {
  const handoff = presentation?.handoffs?.has(r.id);
  const hover = presentation?.onHoverRail;
  return (
    <g
      data-rail={r.id}
      data-search-dim={presentation?.dimmed?.has(r.id) || undefined}
      data-handoff={handoff || undefined}
      data-return={presentation?.returns?.has(r.id) || undefined}
      data-traced={presentation?.rails?.has(r.id) || undefined}
      data-flow={presentation?.flow?.get(r.id)}
    >
      {hover && (
        <path
          className="md-rail-hit"
          d={routePath(route(r.points, undefined, { jumps: r.jumps }))}
          fill="none"
          stroke="transparent"
          strokeWidth={14}
          // Screen pixels, so the target stays grabbable when zoomed out.
          vectorEffect="non-scaling-stroke"
          pointerEvents="stroke"
          onPointerEnter={() => hover(r.id)}
          onPointerLeave={() => hover(null)}
        />
      )}
      <Wire
        id={r.id}
        emphasis={presentation?.rails?.has(r.id)}
        directional={presentation ? true : undefined}
        conditional={presentation ? r.conditional : undefined}
        points={r.points}
        jumps={r.jumps}
        cornerRadii={r.cornerRadii}
        change={r.change === "unchanged" ? "" : r.change}
        label={r.label}
        labelAt={r.labelAt}
        {...(handoff
          ? { labelSize: CROSS_LABEL_SIZE, labelRole: "ink" as const }
          : {})}
      />
    </g>
  );
}

function NameLabel({ part: p }: { part: DiagramPart }) {
  return (
    <SvgText
      x={p.position.x + nameLabelLocal(p)[0]}
      y={p.position.y + nameLabelLocal(p)[1]}
      runs={[[p.identity.name, 600, "ink"]]}
      size={20}
      align="center"
    />
  );
}

function PartView({
  part: p,
  presentation,
  t,
  arrangement,
  reducedMotion,
  markMorph,
  leaving,
}: {
  part: DiagramPart;
  presentation?: FlowPresentation;
  t: number;
  arrangement: string;
  reducedMotion?: boolean;
  markMorph?: number;
  /** The morph's leaving copy: no `data-part-id`, so lookups find the live part. */
  leaving?: boolean;
}) {
  const drawings = useFlowDrawings();
  const parent = usePart();
  // A hovered part plays its own mechanism only while it is stopped: with
  // work on it, the live state stays on screen.
  const work = leaving ? undefined : presentation?.work?.get(p.id);
  const active =
    (presentation?.counts?.get(p.id)?.running ?? 0) > 0 ||
    (work?.runs.length ?? 0) > 0;
  const previewing = !leaving && !active && presentation?.preview === p.id;
  const preview = useMemo(
    () => (previewing ? hoverPreview(p) : null),
    [previewing, p]
  );
  const prefersReduced = useReducedMotion();
  const previewReduced = reducedMotion ?? prefersReduced;
  const previewT = usePreviewClock(preview?.period ?? null, previewReduced);
  // Live work draws on neutral, full-scale parts (the Atlas) only.
  const working =
    work &&
    (work.runs.length > 0 || (work.failed ?? 0) > 0) &&
    p.neutral &&
    p.scale >= 1
      ? work
      : undefined;
  const ctx = useMemo(
    () => ({
      ...parent,
      leadPorts: Object.values(p.ports).map((port) => port.local),
      leadFrame: p.bb,
    }),
    [parent, p.ports, p.bb]
  );
  return (
    <PartContext.Provider value={ctx}>
      <g
        data-scene-part={p.id}
        data-part-kind={p.kind}
        data-testid={leaving ? undefined : presentation?.testIds?.get(p.id)}
        data-search-dim={presentation?.dimmed?.has(p.id) || undefined}
        data-traced={presentation?.traced?.has(p.id) || undefined}
        data-selected={presentation?.selected?.has(p.id) || undefined}
      >
        <MachinePart
          id={leaving ? undefined : p.id}
          part={p.identity}
          labelPlacement={p.labels}
          bb={p.bb}
          timeline={p.timeline}
          t={t}
          view={{ kind: "scenario", name: arrangement }}
          change={p.change}
          changeNote={p.changeNote}
          markMorph={markMorph}
          status={p.status}
          neutral={p.neutral}
          x={p.position.x}
          y={p.position.y}
          scale={p.scale}
          direction={p.direction}
          reducedMotion={reducedMotion}
          accessibleDetail={countDescription(presentation?.counts?.get(p.id))}
          activationHint={p.drill && !leaving ? DRILL_HINT : undefined}
        >
          {(frame) => {
            const draw = Object.prototype.hasOwnProperty.call(drawings, p.kind)
              ? drawings[p.kind]
              : undefined;
            return (
              <>
                {preview ? (
                  preview.draw(previewT, previewReduced)
                ) : working ? (
                  <WorkingPart
                    kind={p.kind}
                    bb={p.bb}
                    work={working}
                    base={draw?.(frame.t, p)}
                    reducedMotion={previewReduced}
                    statusAt={p.changeNote ? undefined : liveCountAt(p)}
                  />
                ) : draw ? (
                  draw(frame.t, p)
                ) : (
                  <PartBox x={p.bb[0]} y={p.bb[1]} w={p.bb[2]} h={p.bb[3]} />
                )}
                {/* Atlas uses unchanged, full-scale neutral parts. Other flows
                  keep their change-note/name slot instead of overlaying it.
                  A working part says its counts in its status line. */}
                {p.neutral && p.scale >= 1 && !p.changeNote && !working && (
                  <LiveCount
                    count={presentation?.counts?.get(p.id)}
                    {...liveCountAt(p)}
                  />
                )}
                {p.drill && <DrillMark bb={p.bb} scale={p.scale} />}
                {p.stageMarks.map((s) => (
                  <StageMark
                    key={s.name}
                    mark={s.change}
                    name={s.name}
                    bb={s.bb}
                    tag={s.tag}
                  />
                ))}
                {Object.entries(p.portChanges).map(([name, mark]) => {
                  const port = p.ports[name];
                  return port ? (
                    <PortMark
                      key={name}
                      mark={mark}
                      name={name}
                      x={port.local[0]}
                      y={port.local[1]}
                      side={port.side}
                    />
                  ) : null;
                })}
              </>
            );
          }}
        </MachinePart>
      </g>
    </PartContext.Provider>
  );
}

/** A region's filled tone; its name sits in the lane above it. */
function RegionFrame({ region }: { region: DiagramRegion }) {
  const f = regionFrame(region);
  return (
    <rect
      className="md-region-frame"
      x={f.x0}
      y={f.y0}
      width={f.x1 - f.x0}
      height={f.y1 - f.y0}
      rx={18}
    />
  );
}
