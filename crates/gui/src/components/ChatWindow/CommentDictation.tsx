import type { DraftDictation } from "../../dictation/useDraftDictation";
import { DictationButton, DictationNotice } from "./DictationControls";
import { LiveDictationStage } from "./DictationStage";

/** What is being dictated into a comment, for below its text. */
export function CommentDictation({ dictation }: { dictation: DraftDictation }) {
  const { start, dismiss, returnFocus } = dictation;
  // The buttons of a problem go away with it.
  const notice = {
    ...dictation,
    start: () => { returnFocus(); start(); },
    dismiss: () => { returnFocus(); dismiss(); },
  };
  return (
    <div className="comment-dictation" data-active={dictation.phase ? "" : undefined}>
      <DictationNotice dictation={notice} draft="comment" />
      <LiveDictationStage dictation={dictation} compact />
    </div>
  );
}

export function CommentDictationButton({ dictation }: { dictation: DraftDictation }) {
  return <DictationButton dictation={dictation} label="Dictate comment" className="comment-dictate" />;
}
