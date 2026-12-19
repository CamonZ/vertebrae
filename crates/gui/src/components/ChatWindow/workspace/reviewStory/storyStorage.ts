import {
  commands,
  type Artifact,
  type ReviewStoryPr,
} from "../../../../bindings";
import { unwrapCommand } from "../../../../query";
import { parseReviewStory, type ReviewStory } from "./reviewStory";

/**
 * Where a PR's story is kept: on its linked ticket (one artifact per PR,
 * under `review-story/<owner>/<repo>#<number>`), else in this app (a file
 * per PR in its data directory, by head) until it is saved to a ticket.
 */

export const prKey = (pr: ReviewStoryPr) =>
  `${pr.owner}/${pr.repo}#${String(pr.number)}`.toLowerCase();

/** The PR's story kept here: the one for `head`, else its newest. */
export async function loadLocalStory(
  pr: ReviewStoryPr,
  head: string
): Promise<ReviewStory | null> {
  const body = await unwrapCommand(commands.loadLocalReviewStory(pr, head));
  return body === null ? null : parseReviewStory(body);
}

/** Keep `story` here as its PR's newest, for its head. */
export async function saveLocalStory(story: ReviewStory): Promise<void> {
  await unwrapCommand(
    commands.saveLocalReviewStory(story.pr, story.head, JSON.stringify(story))
  );
}

/** Forget the PR's stories kept here (once a ticket keeps it). */
export async function forgetLocalStories(pr: ReviewStoryPr): Promise<void> {
  await unwrapCommand(commands.forgetLocalReviewStories(pr));
}

/** The story the ticket keeps for the PR; null when it keeps none (or none readable). */
export async function loadTicketStory(
  ticketId: string,
  pr: ReviewStoryPr
): Promise<ReviewStory | null> {
  const body = await unwrapCommand(commands.loadReviewStory(ticketId, pr));
  return body === null ? null : parseReviewStory(body);
}

/** Keep `story` on the ticket, replacing the PR's last. */
export function saveTicketStory(
  ticketId: string,
  story: ReviewStory
): Promise<Artifact> {
  return unwrapCommand(
    commands.saveReviewStory(
      ticketId,
      story.pr,
      { base: story.base, head: story.head, model: story.model },
      JSON.stringify(story)
    )
  );
}
