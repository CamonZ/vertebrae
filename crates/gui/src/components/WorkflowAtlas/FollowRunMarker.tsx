import { useReducedMotion } from "../../hooks/useReducedMotion";
import type { DiagramPart, DiagramTimeline } from "../MachineDiagram/flow/compile";
import { partCenter } from "./adapter/taskRunMotionModel";
import type { FollowState } from "./followState";

function arrivalRail(
  diagram: DiagramTimeline, destination: string,
  previousStep: string | undefined, handoffOrigin: string | undefined,
) {
  if (previousStep === destination) return undefined;
  const incoming = diagram.rails.filter((r) => r.to.part === destination);
  for (const origin of [previousStep, handoffOrigin]) {
    if (!origin) continue;
    const matches = incoming.filter((r) => r.from.part === origin);
    if (matches.length) return matches.length === 1 ? matches[0] : undefined;
  }
  return undefined;
}

const MARKER_COLOR: Record<FollowState, string> = {
  working: "var(--color-accent)",
  waiting_answer: "var(--color-warn)",
  waiting_children: "var(--color-warn)",
  completed: "var(--color-accent)",
  finished: "var(--color-accent)",
  failed: "var(--color-err)",
  stopped: "var(--color-accent)",
};

export function FollowRunMarker({
  diagram, part, previousStep, handoffOrigin, runId, state,
}: {
  diagram: DiagramTimeline;
  part: DiagramPart;
  previousStep?: string;
  handoffOrigin?: string;
  runId: string;
  state: FollowState;
}) {
  const reducedMotion = useReducedMotion();
  const destination = partCenter(part);
  const rail = arrivalRail(diagram, part.id, previousStep, handoffOrigin);
  const origin = rail && diagram.parts.find((c) => c.id === rail.from.part);
  const motionPath = !reducedMotion && rail && origin
    ? [partCenter(origin), ...rail.points, destination]
        .map(([x, y], i) => `${i === 0 ? "M" : "L"}${String(x)},${String(y)}`)
        .join(" ")
    : undefined;

  return (
    <svg className="uv-taskrun-motion" width={diagram.width} height={diagram.height} aria-label={`Following run ${runId}`}>
      {rail && (
        <polyline points={rail.points.map((p) => p.join(",")).join(" ")} fill="none" stroke="var(--color-accent)" strokeWidth="4" />
      )}
      <g transform={motionPath ? undefined : `translate(${destination.join(" ")})`}>
        {motionPath && <animateMotion path={motionPath} dur="0.6s" fill="freeze" />}
        <rect data-run-state={state} x={-14} y={-9} width={28} height={18} rx={4} fill={MARKER_COLOR[state]} />
      </g>
    </svg>
  );
}
