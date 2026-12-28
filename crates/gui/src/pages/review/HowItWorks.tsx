import { SegmentedControl } from "../../components/molecules/SegmentedControl";
import { DiagramBoxContext, type DiagramBox } from "../../components/shared/diagramBox";
import { FlowSpecBody } from "../../components/shared/FlowSpecView";
import { useFlowSpec } from "../../components/shared/useFlowSpec";
import type { WalkStep } from "../../components/ChatWindow/workspace/hunkWalk/walkSteps";
import type { DiagramPlace, PlayableDiagram } from "./diagrams";
import "../../components/shared/DiagramFrame.css";

/** The diagram fills its frame instead of picking its own height. */
const BOX: DiagramBox = { fill: true, maxFitZoom: 1.5, widened: true };

function Player({ diagram, startBeat, onBeat, onOpen }: {
  diagram: PlayableDiagram;
  startBeat: string | undefined;
  onBeat: (beat: string | undefined) => void;
  onOpen: (step: WalkStep) => void;
}) {
  const state = useFlowSpec(diagram.source);
  const openPart = (part: string) => {
    const step = diagram.parts.get(part);
    if (step) onOpen(step);
  };

  return (
    <div className="review-diagram">
      <DiagramBoxContext.Provider value={BOX}>
        <div className="diagram-fill">
          <FlowSpecBody state={state} onActivatePart={openPart} startBeat={startBeat} onBeat={onBeat} />
        </div>
      </DiagramBoxContext.Provider>
    </div>
  );
}

/** One diagram at a time. It says which beat it is on, and its parts lead to their code. */
export function HowItWorks({ diagrams, place, onChoose, onBeat, onOpen }: {
  diagrams: readonly PlayableDiagram[];
  place: DiagramPlace;
  onChoose: (at: number) => void;
  onBeat: (beat: string | undefined) => void;
  onOpen: (step: WalkStep) => void;
}) {
  const { at } = place;
  const diagram = diagrams.at(at);
  if (!diagram) return null;

  return (
    <section className="review-how" data-held="first" aria-label="How it works">
      <header>
        <h2>How it works</h2>
        {diagrams.length > 1 && (
          <SegmentedControl
            ariaLabel="Diagram"
            options={diagrams.map(({ title }, index) => ({ value: String(index), label: title || `Diagram ${String(index + 1)}` }))}
            value={String(at)}
            onChange={(value) => { onChoose(Number(value)); }}
          />
        )}
      </header>
      <Player key={at} diagram={diagram} startBeat={place.beat} onBeat={onBeat} onOpen={onOpen} />
      {diagram.parts.size > 0 && <p className="review-meta">Click a part to open its code.</p>}
    </section>
  );
}
