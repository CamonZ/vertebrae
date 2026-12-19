import { useEffect, useRef, useState, type RefObject } from "react";
import type { PipelineSummary } from "../../../bindings";
import { useReducedMotion } from "../../../hooks/useReducedMotion";
import type { DiagramTimeline } from "../../MachineDiagram/flow/compile";
import type { AtlasMachineFlow } from "./buildMachineFlow";
import { along, ARRIVE_MS, MAX_TRAVELLING, railForMove, taskRunMoves, TRAVEL_MS, type MoveSource } from "./taskRunMotionModel";

interface Travel {
  readonly key: string;
  readonly rail: string;
  readonly start: number;
}

export function TaskRunMotion({
  summary, model, diagram, viewport, source = taskRunMoves, reducedMotion,
}: {
  summary: PipelineSummary;
  model: Pick<AtlasMachineFlow, "transitions">;
  diagram: DiagramTimeline;
  viewport?: RefObject<HTMLElement | null>;
  source?: MoveSource;
  reducedMotion?: boolean;
}) {
  const prefersReduced = useReducedMotion();
  const reduced = reducedMotion ?? prefersReduced;
  const [travels, setTravels] = useState<readonly Travel[]>([]);
  const [now, setNow] = useState(0);
  const visible = useRef(true);
  const latest = useRef({ summary, model, diagram });
  latest.current = { summary, model, diagram };
  const seq = useRef(0);

  useEffect(() => {
    const el = viewport?.current;
    if (!el || typeof IntersectionObserver === "undefined") return;
    const io = new IntersectionObserver((entries) => { visible.current = entries.some((e) => e.isIntersecting); });
    io.observe(el);
    return () => { io.disconnect(); };
  }, [viewport]);

  useEffect(
    () =>
      source((move) => {
        const cur = latest.current;
        if (!visible.current || document.hidden) return;
        const rail = railForMove(cur.summary, cur.model, move.from_step_id, move.to_step_id);
        if (!rail || !cur.diagram.rails.some((r) => r.id === rail)) return;
        const start = performance.now();
        setTravels((c) => (c.length >= MAX_TRAVELLING ? c : [...c, { key: `${move.task_run_id}:${String(seq.current++)}`, rail, start }]));
        setNow(start);
      }),
    [source],
  );

  const active = travels.length > 0;
  useEffect(() => {
    if (!reduced || !active) return;
    const timer = setTimeout(() => {
      const t = performance.now();
      setTravels((c) => c.filter((m) => t - m.start < ARRIVE_MS));
    }, ARRIVE_MS);
    return () => { clearTimeout(timer); };
  }, [reduced, active, travels]);

  useEffect(() => {
    if (!active || reduced) return;
    let frame = requestAnimationFrame(function tick(t) {
      setNow(t);
      setTravels((c) => {
        const next = c.filter((m) => t - m.start < TRAVEL_MS);
        return next.length === c.length ? c : next;
      });
      frame = requestAnimationFrame(tick);
    });
    return () => { cancelAnimationFrame(frame); };
  }, [active, reduced]);

  if (!active) return null;
  const railById = new Map(diagram.rails.map((r) => [r.id, r]));
  return (
    <svg
      className="uv-taskrun-motion" width={diagram.width} height={diagram.height}
      viewBox={`0 0 ${String(diagram.width)} ${String(diagram.height)}`} aria-hidden="true" data-testid="taskrun-motion"
    >
      {travels.map((m) => {
        const rail = railById.get(m.rail);
        if (!rail) return null;
        const p = along(rail.points, reduced ? 1 : Math.min(1, (now - m.start) / TRAVEL_MS));
        return <rect key={m.key} className="uv-taskrun-card" data-rail={m.rail} x={p[0] - 13} y={p[1] - 9} width={26} height={18} rx={4} />;
      })}
    </svg>
  );
}
