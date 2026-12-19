export type GraphEdgeKind = "step" | "handoff" | "loop";
export type GraphEdgeState = "" | "lit" | "dim";

export interface GraphEdgeProps {
  d: string;
  kind?: GraphEdgeKind;
  state?: GraphEdgeState;
  back?: boolean;
  solid?: boolean;
  live?: boolean;
  markerEnd?: string | null;
}

function defaultMarker(kind: GraphEdgeKind, state: GraphEdgeState, back: boolean): string {
  if (state === "lit" && back) return "url(#ge-arrow-back)";
  if (kind === "loop") return "url(#ge-loop)";
  if (state === "lit") return "url(#ge-arrow-lit)";
  if (state === "dim") return "url(#ge-arrow-dim)";
  return "url(#ge-arrow)";
}

export function GraphEdge({ d, kind = "step", state = "", back = false, solid, live, markerEnd }: GraphEdgeProps) {
  const marker = markerEnd !== undefined ? (markerEnd ?? undefined) : defaultMarker(kind, state, back);
  if (live) {
    return (
      <path className="gedge live" d={d} markerEnd={marker}>
        <animate attributeName="stroke-dashoffset" from="0" to="-16" dur="1.4s" repeatCount="indefinite" />
      </path>
    );
  }
  const cls = `gedge k-${kind}${solid ? " solid" : ""}${state ? ` ${state}` : ""}${back ? " back" : ""}`;
  return <path className={cls} d={d} markerEnd={marker} />;
}
