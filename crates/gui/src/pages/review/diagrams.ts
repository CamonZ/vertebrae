import { firstShown, type FlowRegistry } from "../../components/MachineDiagram/flow";
import { compiledFlow } from "../../components/shared/useFlowSpec";
import type { ToldDiagram } from "./story";

/** A diagram that can be drawn, with its beats in the order they play when it opens. */
export interface PlayableDiagram extends ToldDiagram {
  beatIds: readonly string[];
}

/** Where a diagram is opened: the first one from its start, unless said otherwise. */
export interface DiagramPlace {
  /** Position among the playable diagrams. */
  at: number;
  beat?: string | undefined;
}

/** The diagrams that can be drawn; one that cannot is left out. */
export function playable(diagrams: readonly ToldDiagram[], registry: FlowRegistry): PlayableDiagram[] {
  return diagrams.flatMap((diagram) => {
    const flow = compiledFlow(diagram.source, registry);
    return flow ? [{ ...diagram, beatIds: (firstShown(flow)?.beats ?? []).flatMap(({ id }) => id ?? []) }] : [];
  });
}

/** The chapter a diagram shows at a beat; null when the story does not say. */
export const chapterAtBeat = ({ beats, chapter }: ToldDiagram, beat: string | undefined): number | null =>
  (beat === undefined ? undefined : beats.get(beat)) ?? chapter;

/** The first diagram and beat that show `chapter`, else the first diagram. */
export function placeShowing(diagrams: readonly PlayableDiagram[], chapter: number | null): DiagramPlace {
  if (chapter === null) return { at: 0 };
  for (const [at, diagram] of diagrams.entries()) {
    const beat = diagram.beatIds.find((id) => chapterAtBeat(diagram, id) === chapter);
    if (beat !== undefined) return { at, beat };
  }
  return { at: Math.max(0, diagrams.findIndex((diagram) => diagram.chapter === chapter)) };
}
