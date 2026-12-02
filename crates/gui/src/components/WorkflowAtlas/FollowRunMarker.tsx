import type {
  DiagramPart,
  DiagramTimeline,
} from "../MachineDiagram/flow/compile";
import { partCenter } from "./adapter/taskRunMotionModel";
import { useReducedMotion } from "../MachineDiagram/useReducedMotion";
import type { FollowState } from "./followState";

/** Prefer the actual step connection. An inter-workflow handoff may instead
 * start at the workflow boundary. Either origin must identify a unique rail. */
function arrivalRail(
  diagram: DiagramTimeline,
  destination: string,
  previousStep: string | undefined,
  handoffOrigin: string | undefined
) {
  // A retry parks at the same step even if that step has a self-loop.
  if (previousStep === destination) return;
  const incoming = diagram.rails.filter((rail) => rail.to.part === destination);
  for (const origin of [previousStep, handoffOrigin]) {
    if (!origin) continue;
    const matches = incoming.filter((rail) => rail.from.part === origin);
    if (matches.length) return matches.length === 1 ? matches[0] : undefined;
  }
}

const MARKER_COLOR: Record<FollowState, string> = {
  working: "var(--color-accent)",
  waiting_answer: "var(--color-warn)",
  waiting_children: "var(--color-warn)",
  completed: "var(--color-accent)",
  finished: "var(--color-accent)",
  failed: "var(--color-err)",
  stopped: "var(--color-accent)",
  pending: "var(--color-accent)",
};

interface MarkerProps {
  diagram: DiagramTimeline;
  part: DiagramPart;
  previousStep: string | undefined;
  handoffOrigin: string | undefined;
  runId: string;
  state: FollowState;
}

export function FollowRunMarker({
  diagram,
  part,
  previousStep,
  handoffOrigin,
  runId,
  state,
}: MarkerProps) {
  const reducedMotion = useReducedMotion();
  const destination = partCenter(part);
  const rail = arrivalRail(diagram, part.id, previousStep, handoffOrigin);
  const origin =
    rail && diagram.parts.find((candidate) => candidate.id === rail.from.part);
  let motionPath: string | undefined;
  if (!reducedMotion && rail && origin) {
    const points = [partCenter(origin), ...rail.points, destination];
    motionPath = points
      .map(([x, y], index) => `${index === 0 ? "M" : "L"}${x},${y}`)
      .join(" ");
  }

  return (
    <svg
      className="uv-taskrun-motion"
      width={diagram.width}
      height={diagram.height}
      aria-label={`Following run ${runId}`}
    >
      {rail && (
        <polyline
          points={rail.points.map((point) => point.join(",")).join(" ")}
          fill="none"
          stroke="var(--color-accent)"
          strokeWidth="4"
        />
      )}
      <g
        transform={
          motionPath ? undefined : `translate(${destination.join(" ")})`
        }
      >
        {motionPath && (
          <animateMotion path={motionPath} dur="0.6s" fill="freeze" />
        )}
        <rect
          data-run-state={state}
          x={-14}
          y={-9}
          width={28}
          height={18}
          rx={4}
          fill={MARKER_COLOR[state]}
        />
      </g>
    </svg>
  );
}
