import type { ReviewDiscussion, ReviewDiscussionAgent } from "../../bindings";
import { removeSessionsFromRuntime } from "../../chat/chatLayout";
import {
  discussionTurn,
  SelectionDiscussions,
} from "../../components/ChatWindow/selectionDiscussions";
import {
  askIn,
  sendMode,
  subscribeCloseInactiveProcesses,
} from "../../components/ChatWindow/selectionDiscussionProcess";
import {
  applyModel,
  runsOn,
  type ReadyModelChoice,
} from "../../components/ChatWindow/discussionSessionModel";
import type { WorktreeSnapshot } from "../../components/thread/toolChange/diffComments";
import { lookupChat, useChatStore } from "../../stores/chatStore";
import { threadOf } from "./discussionPlaces";

/** A review's discussions: which are drawn where, and which the daemon had. */
interface Held {
  controller: SelectionDiscussions;
  /** IDs the daemon listed last. One it no longer lists was deleted. */
  listed: ReadonlySet<string>;
}

const reviews = new Map<string, Held>();

/**
 * One controller per review, kept when its page closes: an answer under way
 * is finished, and its idle process then closed, with nobody looking.
 */
function held(reviewId: string): Held {
  const known = reviews.get(reviewId);
  if (known) return known;

  const made = {
    controller: new SelectionDiscussions(),
    listed: new Set<string>(),
  };
  subscribeCloseInactiveProcesses(made.controller);
  reviews.set(reviewId, made);
  return made;
}

export const discussionsOf = (reviewId: string) => held(reviewId).controller;

export function forgetDiscussion(controller: SelectionDiscussions, id: string) {
  controller.remove(id);
  useChatStore.setState((state) =>
    removeSessionsFromRuntime(state, new Set([id]))
  );
}

interface Place {
  reviewId: string;
  /** The project's main checkout. */
  projectPath: string;
}

/** The conversation of a discussion whose agent ran before this app started. */
function restoreSession(
  id: string,
  agent: ReviewDiscussionAgent,
  { reviewId, projectPath }: Place
) {
  useChatStore.getState().openDiscussionSession({
    id,
    harness: agent.harness,
    providerId: agent.provider_id,
    providerResumeId: agent.provider_resume_id,
    projectPath,
    discussionBinding: { reviewId, worktreePath: agent.working_dir },
  });
  applyModel(id, {
    modelId: agent.model_id ?? "",
    reasoningEffort: agent.reasoning_effort,
    speedTier: agent.speed_tier,
    personality: null,
  });
}

/** Take what the daemon has, as drawn on the revision it was placed on. */
export function syncDiscussions(
  discussions: readonly ReviewDiscussion[],
  snapshot: WorktreeSnapshot,
  place: Place
) {
  const review = held(place.reviewId);
  const { controller } = review;
  const ids = new Set(discussions.map(({ discussion }) => discussion.id));
  // One just started is not in a list read before it.
  for (const id of review.listed)
    if (!ids.has(id)) forgetDiscussion(controller, id);
  review.listed = ids;

  for (const { discussion } of discussions) {
    const { id, agent, question } = discussion;
    if (agent && !lookupChat(id)) restoreSession(id, agent, place);
    // Never answered: asking again is one key.
    if (!agent && !controller.thread(id))
      controller.setDraft(id, { question, comments: [] });
  }
  controller.restore(
    discussions.map((discussion) => threadOf(discussion, snapshot))
  );
  controller.reconcile(snapshot);
}

/** The discussion's session, reading the branch where it is checked out now. */
function sessionFor(
  id: string,
  choice: ReadyModelChoice,
  checkout: string,
  { reviewId, projectPath }: Place
) {
  const discussionBinding = { reviewId, worktreePath: checkout };
  const session = lookupChat(id);
  if (!session) {
    useChatStore.getState().openDiscussionSession({
      id,
      harness: choice.harness,
      providerId: choice.providerId,
      projectPath,
      discussionBinding,
    });
  } else if (session.discussion?.worktreePath !== checkout) {
    useChatStore.setState(({ sessions }) => ({
      sessions: {
        ...sessions,
        [id]: { ...session, discussion: discussionBinding },
      },
    }));
  }
  // A conversation stays with the provider that has it.
  if (!session || runsOn(session, choice)) applyModel(id, choice);
}

export async function askDiscussion(
  id: string,
  text: string,
  choice: ReadyModelChoice,
  checkout: string,
  place: Place
) {
  const controller = discussionsOf(place.reviewId);
  const question = text.trim();
  const thread = controller.thread(id);
  if (!question || !thread || sendMode(lookupChat(id), false) !== "send")
    return;

  sessionFor(id, choice, checkout, place);
  controller.sent(id, id, false);
  // The daemon tells the agent what the discussion is about.
  const { payload, notesOutdated } = discussionTurn(thread, true, question);
  const asked = {
    kind: "user" as const,
    text: question,
    timestamp: new Date().toISOString(),
  };
  if (await askIn(id, asked, payload)) controller.sent(id, id, notesOutdated);
}
