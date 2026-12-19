import { useId, useState, type FormEvent } from "react";
import { Button, Input } from "../../../atoms";
import { SegmentedControl } from "../../../molecules/SegmentedControl";
import { plural } from "./reviewStory";
import { StoryProgressNote } from "./StoryProgressNote";
import type { ReviewStoryState, StoryOrderKey } from "./useReviewStory";

const ORDERS = [
  { value: "story", label: "Story" },
  { value: "source", label: "Source order" },
] as const satisfies ReadonlyArray<{ value: StoryOrderKey; label: string }>;

const HOME_LABEL = {
  ticket: "kept on the ticket",
  local: "kept in this app",
  unsaved: "not saved",
} as const;

/**
 * The walk's story controls: its order when there is a story, else writing
 * one; placing the hunks it has not placed; writing it anew (once
 * confirmed: it replaces the story and asks the model again); stopping the
 * model while it writes; and keeping a story written without a ticket on
 * one. Why a story cannot be written is shown, not only told on hover.
 * Keyed by the story's scope, so a confirmation open for one PR does not
 * stay open for the next.
 */
export function StoryControls({ story: state }: { story: ReviewStoryState }) {
  const { story, walk, home, busy, progress, error, blocked, dropped } = state;
  const [asking, setAsking] = useState<"saving" | "rewriting" | null>(null);
  const [ticket, setTicket] = useState("");
  const why = useId();
  const submit = (event: FormEvent) => {
    event.preventDefault();
    if (!ticket.trim()) return;
    void state.saveToTicket(ticket).then((saved) => {
      if (saved) {
        setAsking(null);
        setTicket("");
      }
    });
  };
  const unplaced = walk?.unplaced.length ?? 0;
  const running = busy === "generating" || busy === "amending";
  const writable = (!story && busy !== "loading") || (story && unplaced > 0);
  return (
    <div className="review-story-controls">
      {walk && (
        <SegmentedControl
          ariaLabel="Walk order"
          options={ORDERS}
          value={state.orderKey}
          onChange={state.setOrder}
        />
      )}
      <span className="review-story-note review-story-keys">
        {state.orderKey === "story" && walk ? "Chapters" : "Files"}{" "}
        <kbd aria-hidden className="hunk-walk-kbd">
          ⌥⇧↑↓
        </kbd>
        <span className="sr-only">: Option Shift Up or Down</span>
      </span>
      {!story && busy !== "loading" && (
        <Button
          size="sm"
          variant="secondary"
          loading={busy === "generating"}
          disabled={!!blocked || busy !== null}
          aria-describedby={blocked ? why : undefined}
          onClick={state.generate}
        >
          Generate story
        </Button>
      )}
      {story && unplaced > 0 && (
        <Button
          size="sm"
          variant="secondary"
          loading={busy === "amending"}
          disabled={!!blocked || busy !== null}
          aria-describedby={blocked ? why : undefined}
          onClick={state.amend}
        >
          Update story · place {plural(unplaced, "hunk")}
        </Button>
      )}
      {blocked && writable && (
        <span id={why} className="review-story-note">
          {blocked}
        </span>
      )}
      {running && (
        <Button size="sm" variant="ghost" onClick={state.stop}>
          Stop
        </Button>
      )}
      {story && asking !== "rewriting" && (
        <Button
          size="sm"
          variant="ghost"
          disabled={!!blocked || busy !== null}
          title="Replace this story with a new one"
          onClick={() => { setAsking("rewriting"); }}
        >
          Write a new story
        </Button>
      )}
      {asking === "rewriting" && (
        <div
          role="group"
          aria-label="Write a new story"
          className="review-story-save"
        >
          <span className="review-story-note">
            Replace this story? The model reads every hunk again.
          </span>
          <Button
            size="sm"
            variant="secondary"
            onClick={() => {
              setAsking(null);
              state.generate();
            }}
          >
            Replace story
          </Button>
          <Button size="sm" variant="ghost" onClick={() => { setAsking(null); }}>
            Cancel
          </Button>
        </div>
      )}
      {story && (
        <span className="review-story-note review-story-provenance">
          By {story.model} · {HOME_LABEL[home?.kind ?? "ticket"]}
        </span>
      )}
      {story && home?.kind !== "ticket" && asking !== "saving" && (
        <Button
          size="sm"
          variant="ghost"
          loading={busy === "saving"}
          disabled={busy !== null}
          title={
            state.ticket
              ? "Keep the story on this conversation's ticket"
              : "Keep the story on a ticket, named by its ID"
          }
          onClick={() =>
            { if (state.ticket) void state.saveToTicket(); else setAsking("saving"); }
          }
        >
          Save to ticket
        </Button>
      )}
      {asking === "saving" && (
        <form
          className="review-story-save"
          aria-label="Save the story to a ticket"
          onSubmit={submit}
        >
          <Input
            aria-label="Ticket ID"
            placeholder="Ticket ID"
            mono
            autoFocus
            value={ticket}
            onChange={(event) => { setTicket(event.target.value); }}
            onKeyDown={(event) => {
              if (event.key === "Escape") {
                event.stopPropagation();
                setAsking(null);
              }
            }}
          />
          <Button
            size="sm"
            type="submit"
            loading={busy === "saving"}
            disabled={!ticket.trim() || busy !== null}
          >
            Save
          </Button>
          <Button size="sm" variant="ghost" onClick={() => { setAsking(null); }}>
            Cancel
          </Button>
        </form>
      )}
      {running && progress && (
        <StoryProgressNote kind={busy} progress={progress} />
      )}
      <div role="status" className="review-story-status">
        {!running && dropped > 0 && (
          <p className="review-story-note">
            The model named {plural(dropped, "hunk")} wrongly or twice; the app
            placed every hunk once.
          </p>
        )}
      </div>
      {error && (
        <p role="alert" className="review-story-error">
          {error}
        </p>
      )}
    </div>
  );
}
