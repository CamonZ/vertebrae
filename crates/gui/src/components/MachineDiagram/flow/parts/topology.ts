/** Workflow topology is a transition graph, independent of story card conversions. */
import type { AnyPartKind, PortDef } from "../registry";
import { sideGates } from "./common";

export const topologyField = {
  type: "boolean",
  default: false,
  description:
    "show configured structure without an observed execution; defaults to scale 1 for readable detail labels across all arrangements; explicit scale overrides this",
} as const;

export const transitionTokens = [
  "payload",
  "request",
  "data",
  "result",
] as const;

/** Retain story token validation unless the instance explicitly requests topology. */
export function topologyPorts(ports: Readonly<Record<string, PortDef>>) {
  return Object.fromEntries(
    Object.entries(ports)
      .filter(([name]) => name === "in" || name === "out")
      .map(([name, port]) => [name, { ...port, tokens: transitionTokens }])
  );
}

export function workflowTopology(def: AnyPartKind): AnyPartKind {
  return {
    ...def,
    props: { ...def.props, topology: topologyField },
    resolve: (props) => {
      const resolved = def.resolve?.(props) ?? {};
      if (!props.topology) return resolved;
      const ports = topologyPorts(resolved.ports ?? def.ports);
      return {
        ...resolved,
        neutral: true,
        ports,
        gates: () => sideGates(ports),
      };
    },
  };
}

/**
 * A station (workflow or factory) drawn as configured structure: no observed
 * status line, and every station port kept (unlike step parts, a station's
 * ports are its transitions). Live counts come from the host's presentation.
 */
export function stationTopology(def: AnyPartKind): AnyPartKind {
  return {
    ...def,
    props: {
      ...def.props,
      topology: {
        ...topologyField,
        description:
          "show configured structure without an observed execution (no status line); ports are unchanged",
      },
    },
    resolve: (props) => {
      const resolved = def.resolve?.(props) ?? {};
      return props.topology ? { ...resolved, neutral: true } : resolved;
    },
  };
}

/** Injective UTF-16 encoding: punctuation, Unicode and names resembling defaults stay distinct. */
export function decisionPort(name: string): string {
  return `rule_${Array.from({ length: name.length }, (_, i) =>
    name.charCodeAt(i).toString(16).padStart(4, "0")
  ).join("")}`;
}

export interface RouteTopologyProps {
  readonly decisions?: readonly string[];
  readonly defaultDecision?: boolean;
}

/** The in port's height: the rail the route sits on. */
const IN_Y = 200;
/** Pitch between decision rows. */
const ROW_PITCH = 40;
/** Room between the outermost port and the frame's top or bottom edge. */
const PORT_ROOM = 40;

/**
 * Ordered rows reserve enough horizontal and vertical room for complete
 * labels. The rows are centred on the in port (the rail's height), so the
 * frame is symmetric about it and every port sits on a straight side well
 * clear of the corners, whatever the number of decisions.
 */
export function routeTopology(props: RouteTopologyProps) {
  const names = Array.isArray(props.decisions)
    ? props.decisions.filter((name): name is string => typeof name === "string")
    : [];
  const labels = [
    ...names.map((label) => ({ id: decisionPort(label), label })),
    ...(props.defaultDecision ? [{ id: "default", label: "default" }] : []),
  ];
  const width = Math.max(
    200,
    ...labels.map(({ label }) => label.length * 18 + 96)
  );
  const spread = Math.max(0, labels.length - 1) * ROW_PITCH;
  const height = Math.max(120, spread + 2 * PORT_ROOM);
  const top = IN_Y - height / 2;
  const bb = [200, top, width, height] as const;
  const rows = labels.map((row, i) => ({
    ...row,
    x: 200 + width,
    y: IN_Y + (i - (labels.length - 1) / 2) * ROW_PITCH,
  }));
  const ports: Record<string, PortDef> = {
    in: {
      side: "W",
      x: 200,
      y: IN_Y,
      direction: "in",
      tokens: transitionTokens,
    },
    ...Object.fromEntries(
      rows.map((row) => [
        row.id,
        {
          side: "E",
          x: row.x,
          y: row.y,
          direction: "out",
          tokens: transitionTokens,
          description: row.label,
        } satisfies PortDef,
      ])
    ),
  };
  return {
    bb,
    rows,
    ports,
    status: { x: 200 + width / 2, y: top + height + 32 },
  };
}
