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
  type ThreadAnchor,
} from "./selectionDiscussions";
import type { TextSelectionAnchor } from "./assistantTextComments";
import type { DiscussionModel } from "../../utils/inlineDiscussionModel";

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
  /** Send a selection to the main chat; absent where there is none. */
  attach?: (anchor: CodeSelection, outdated?: boolean, question?: string) => void;
  /**
   * Send to main chat: a discussion's selection, or, when it reads a GitHub
   * thread, that thread with the discussion. Absent without a main chat.
   */
  attachThread?: (id: string, question: string) => void;
  commentToMain?:
    | ((id: string, quote: TextSelectionAnchor, body: string) => void)
    | undefined;
  /**
   * Open a discussion where it is listed or drawn, or close the open one.
   * `focus` puts the caret in the opened discussion's composer.
   */
  reopen: (id: string | null, options?: { focus?: boolean }) => void;
  send(id: string, text: string): void;
  cancel(id: string): void;
  deleteDiscussion(id: string): Promise<void>;
  /** Place file discussions again, after their files may have changed. */
  filesChanged?: () => void;
  /** Show only the latest response of a thread, or every turn again. */
  toggleCollapsed(id: string): void;
  /** The thread's composer took the focus `reopen` asked for. */
  focusTaken(id: string): void;
  /**
   * The thread's composer left the page with the focus in it. An open thread
   * that is drawn elsewhere takes it back there.
   */
  focusLeft?: (id: string) => void;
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
  /** Hears every change of a draft, also from another place that shows it. */
  subscribeDrafts: (listener: () => void) => () => void;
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
