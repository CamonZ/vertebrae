import {
  createContext,
  useContext,
  useState,
  useSyncExternalStore,
  type ReactNode,
} from "react";
import {
  SelectionDiscussions,
  type CodeSelection,
  type DiscussionDraft,
  type DiscussionLink,
  type DiscussionState,
  type SelectionThread,
  type ThreadAnchor,
} from "./selectionDiscussions";
import type { ReviewAnchorLocation } from "../../bindings";
import type { TextSelectionAnchor } from "./assistantTextComments";
import type { CodeEntity } from "./codeEntity";
import type { DiscussionModel } from "../../utils/inlineDiscussionModel";
import type { WorktreeSnapshot } from "../thread/toolChange/diffComments";
import type { PlacedThread } from "./workspace/githubReview/model";

/**
 * Whether a GitHub thread's new discussion opened, and which; else why not:
 * the capture's error, or null when it cannot start here (or one is
 * already starting).
 */
export type GithubDiscussResult =
  | { opened: true; id: string }
  | { opened: false; error: string | null };

export interface DiscussionActions {
  canAsk: boolean;
  canAskFullFile?: boolean;
  select(anchor: CodeSelection | null): void;
  /** Start a discussion; `links` are the threads it reads (included chips). */
  discuss(
    anchor: CodeSelection,
    question: string,
    links?: readonly DiscussionLink[]
  ): Promise<boolean>;
  /** Have the agent change the code; absent where it only answers. */
  editing?: {
    /** Start a discussion with what to change; whether it started. */
    start(anchor: CodeSelection, request: string): Promise<boolean>;
    ask(id: string, request: string): void;
  };
  discussEntity(
    anchor: CodeSelection,
    entity: CodeEntity,
    questions: { first: string; followUp: string }
  ): Promise<void>;
  /**
   * Start a new private discussion of a GitHub review thread's lines that
   * reads the thread. Its existing discussions are `linkedTo` it.
   */
  discussGithub(placed: PlacedThread): Promise<GithubDiscussResult>;
  /** The discussions linked to a GitHub thread, in creation order. */
  linkedTo(githubThreadId: string): SelectionThread[];
  /** Send a selection to the main chat; absent where there is none. */
  attach?: (anchor: CodeSelection, outdated?: boolean, question?: string) => void;
  /**
   * Where a selection in the worktree's Changes reads its lines (the shown
   * comparison's side); null for any other selection.
   */
  locate?(anchor: CodeSelection): ReviewAnchorLocation | null;
  /**
   * Send to main chat: a discussion's selection, or, when it reads a GitHub
   * thread, that thread with the discussion. Absent without a main chat.
   */
  attachThread?: (id: string, question: string) => void;
  commentToMain?:
    | ((id: string, quote: TextSelectionAnchor, body: string) => void)
    | undefined;
  /** Whether Send to main chat is offered for GitHub threads here. */
  canAttachGithub: boolean;
  /** Send to main chat for a GitHub thread, alone. */
  attachGithub(placed: PlacedThread): void;
  /**
   * `focus` puts the caret in the opened discussion's composer. `inPlace`
   * opens it where it is listed instead of showing its anchor in Changes.
   */
  reopen: (
    id: string | null,
    options?: { focus?: boolean; inPlace?: boolean }
  ) => void;
  send(id: string, text: string): void;
  cancel(id: string): void;
  deleteDiscussion(id: string): Promise<void>;
  reconcile(snapshot: WorktreeSnapshot): void;
  /** Show only the latest response of a thread, or every turn again. */
  toggleCollapsed(id: string): void;
  /** The thread's composer took the focus `reopen` asked for. */
  focusTaken(id: string): void;
  /**
   * The thread's composer left the page with the focus in it. An open thread
   * that is drawn elsewhere takes it back there.
   */
  focusLeft?: (id: string) => void;
  /** Changes showed what `reveal` asked for. */
  revealed(nonce: number): void;
  /** Show a GitHub thread in Changes (a discussion's thread chip). */
  revealGithub(githubThreadId: string): void;
  /**
   * Save links of a discussion (what it posted, what it reads); it stays
   * where it is. Rejects when the save failed, for the caller to offer
   * linking again.
   */
  link(id: string, links: readonly DiscussionLink[]): Promise<void>;
  /** Remove one link; a failed save says why. */
  unlink(id: string, link: DiscussionLink): Promise<void>;
  /** A thread's unsent question, kept while it is closed. */
  draft(id: string): DiscussionDraft;
  setDraft(id: string, draft: DiscussionDraft): void;
}

/** Presentation-only state, kept per thread while the pane is open. */
export interface DiscussionPresentation {
  /** Threads showing only their latest response. */
  collapsed: ReadonlySet<string>;
  /** The thread whose composer should take focus once it renders. */
  focusRequest: string | null;
}

export type DiscussionValue = DiscussionState &
  DiscussionActions &
  DiscussionPresentation & {
    projectPath?: string;
    anchorError: string | null;
    /** What a thread's agent is changing or changed, with `editing`. */
    editsOf?: (id: string) => { underWay: string | null; made: ReactNode };
  };

export const SelectionDiscussionActionsContext =
  createContext<DiscussionActions | null>(null);

/** Without a main chat no comment is left for it: lines are only asked about. */
export function useAsksOnly(): boolean {
  const actions = useContext(SelectionDiscussionActionsContext);
  return actions !== null && !actions.attach;
}

export const SelectionDiscussionAnchorsContext = createContext<
  readonly ThreadAnchor[]
>([]);

/** The selected anchor changes only on an explicit selection, never on streamed text. */
export const SelectionDiscussionSelectionContext =
  createContext<CodeSelection | null>(null);

export const SelectionDiscussionContext = createContext<DiscussionValue | null>(
  null
);

/**
 * The discussion model, loaded once something needs it: a discussion, or
 * a caller that asks with `want` (a review story).
 */
export const SelectionDiscussionModelContext =
  createContext<DiscussionModel | null>(null);

/** What the header's Discussions toggle and the switcher count show. */
export function useDiscussionSummary(): { count: number; alert: boolean } {
  const discussion = useContext(SelectionDiscussionContext);
  return {
    count: discussion?.threads.length ?? 0,
    alert: !!discussion?.anchorError,
  };
}

/**
 * The chat's discussion controller, made anew when `key` (its checkout and
 * chat) changes, and its thread count: the side column's Discussions count
 * is needed outside the provider, by the chat's shortcuts.
 */
export function useChatDiscussions(key: string): {
  controller: SelectionDiscussions;
  count: number;
} {
  const [owned, setOwned] = useState(() => ({
    key,
    controller: new SelectionDiscussions(),
  }));
  let { controller } = owned;
  if (owned.key !== key) {
    controller = new SelectionDiscussions();
    setOwned({ key, controller });
  }
  const count = useSyncExternalStore(
    controller.subscribe,
    () => controller.getSnapshot().threads.length
  );
  return { controller, count };
}
