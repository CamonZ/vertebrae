import { useCallback, useEffect, useState } from "react";
import ELK, { type ElkNode, type ElkExtendedEdge } from "elkjs/lib/elk.bundled.js";

export interface LayoutNode { id: string; width: number; height: number; }
export interface LayoutEdge { id: string; source: string; target: string; }
export interface LayoutPoint { x: number; y: number; }
export interface LayoutEdgePath {
  id: string; source: string; target: string;
  sourcePoint?: LayoutPoint; targetPoint?: LayoutPoint; bendPoints: LayoutPoint[];
}
export interface LayoutResult {
  nodes: Map<string, { x: number; y: number }>;
  edges: Map<string, LayoutEdgePath>;
  isLayouting: boolean;
  error: string | null;
}
export interface ElkLayoutOptions {
  direction?: "RIGHT" | "DOWN" | "LEFT" | "UP";
  nodeSpacing?: number;
  layerSpacing?: number;
  algorithm?: "layered" | "force" | "stress" | "mrtree";
}

export const elk = new ELK();

function buildElkGraph(nodes: LayoutNode[], edges: LayoutEdge[], options: ElkLayoutOptions): ElkNode {
  return {
    id: "root",
    layoutOptions: {
      "elk.algorithm": options.algorithm ?? "layered",
      "elk.direction": options.direction ?? "RIGHT",
      "elk.spacing.nodeNode": String(options.nodeSpacing ?? 50),
      "elk.layered.spacing.nodeNodeBetweenLayers": String(options.layerSpacing ?? 150),
      "elk.layered.cycleBreaking.strategy": "GREEDY",
      "elk.layered.feedbackEdges": "true",
      "elk.edgeRouting": "ORTHOGONAL",
      "elk.layered.crossingMinimization.strategy": "LAYER_SWEEP",
      "elk.layered.nodePlacement.strategy": "NETWORK_SIMPLEX",
      "elk.padding": "[top=20,left=20,bottom=20,right=20]",
    },
    children: nodes.map(({ id, width, height }) => ({ id, width, height })),
    edges: edges.map(({ id, source, target }) => ({ id, sources: [source], targets: [target] })) as ElkExtendedEdge[],
  };
}

function extractPositions(graph: ElkNode): Map<string, { x: number; y: number }> {
  const positions = new Map<string, { x: number; y: number }>();
  for (const child of graph.children ?? []) {
    if (child.x !== undefined && child.y !== undefined) positions.set(child.id, { x: child.x, y: child.y });
  }
  return positions;
}

function extractEdgePaths(graph: ElkNode): Map<string, LayoutEdgePath> {
  const paths = new Map<string, LayoutEdgePath>();
  for (const edge of graph.edges ?? []) {
    const section = edge.sections?.at(0);
    const entry: LayoutEdgePath = {
      id: edge.id, source: edge.sources.at(0) ?? "", target: edge.targets.at(0) ?? "",
      bendPoints: section?.bendPoints?.map(({ x, y }) => ({ x, y })) ?? [],
    };
    if (section) {
      entry.sourcePoint = { x: section.startPoint.x, y: section.startPoint.y };
      entry.targetPoint = { x: section.endPoint.x, y: section.endPoint.y };
    }
    paths.set(edge.id, entry);
  }
  return paths;
}

export function useElkLayout(nodes: LayoutNode[], edges: LayoutEdge[], options: ElkLayoutOptions = {}): LayoutResult {
  const [positions, setPositions] = useState<Map<string, { x: number; y: number }>>(() => new Map());
  const [edgePaths, setEdgePaths] = useState<Map<string, LayoutEdgePath>>(() => new Map());
  const [isLayouting, setIsLayouting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const { algorithm, direction, nodeSpacing, layerSpacing } = options;

  const calculateLayout = useCallback(async () => {
    if (nodes.length === 0) { setPositions(new Map()); setEdgePaths(new Map()); return; }
    setIsLayouting(true);
    setError(null);
    try {
      const opts: ElkLayoutOptions = {
        ...(algorithm !== undefined ? { algorithm } : {}),
        ...(direction !== undefined ? { direction } : {}),
        ...(nodeSpacing !== undefined ? { nodeSpacing } : {}),
        ...(layerSpacing !== undefined ? { layerSpacing } : {}),
      };
      const layouted = await elk.layout(buildElkGraph(nodes, edges, opts));
      setPositions(extractPositions(layouted));
      setEdgePaths(extractEdgePaths(layouted));
    } catch (err) {
      console.error("ELK layout error:", err);
      setError(String(err));
    } finally {
      setIsLayouting(false);
    }
  }, [nodes, edges, algorithm, direction, nodeSpacing, layerSpacing]);

  useEffect(() => { void calculateLayout(); }, [calculateLayout]);
  return { nodes: positions, edges: edgePaths, isLayouting, error };
}

export async function calculateElkLayout(
  nodes: LayoutNode[], edges: LayoutEdge[], options: ElkLayoutOptions = {}
): Promise<Map<string, { x: number; y: number }>> {
  return nodes.length === 0 ? new Map() : extractPositions(await elk.layout(buildElkGraph(nodes, edges, options)));
}
