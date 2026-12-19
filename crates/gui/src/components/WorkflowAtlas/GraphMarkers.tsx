const HEAD = "M0,0 L10,5 L0,10 z";

const MARKERS = [
  { id: "ge-arrow", size: "7", fill: "var(--fg-mute)" },
  { id: "ge-arrow-lit", size: "7", fill: "var(--edge-color-lit)" },
  { id: "ge-arrow-back", size: "7", fill: "var(--edge-color-back)" },
  { id: "ge-arrow-dim", size: "7", fill: "color-mix(in oklch, var(--fg-mute) 30%, transparent)" },
  { id: "ge-loop", size: "6.5", fill: "var(--step-route)" },
] as const;

export function GraphMarkers() {
  return (
    <defs>
      {MARKERS.map(({ id, size, fill }) => (
        <marker key={id} id={id} viewBox="0 0 10 10" refX="8" refY="5" markerWidth={size} markerHeight={size} orient="auto-start-reverse">
          <path d={HEAD} fill={fill} />
        </marker>
      ))}
    </defs>
  );
}
