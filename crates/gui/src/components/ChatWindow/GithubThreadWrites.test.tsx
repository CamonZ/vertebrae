import { required } from "../../test/required";
import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { useState, useSyncExternalStore } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  commands as commandBindings,
  type GithubFailure,
  type GithubPrReviewThreads,
  type GithubReviewThread,
  type GithubThreadWrite,
} from "../../bindings";
import { useChatStore } from "../../stores/chatStore";
import { inlineDiscussionCatalog } from "../../test/inlineDiscussionCatalog";
import { SelectionDiscussionProvider } from "./SelectionDiscussionContext";
import { SelectionDiscussions } from "./selectionDiscussions";
import { GithubThreadGroup } from "./workspace/githubReview/GithubThreadCard";
import { ReviewRail } from "./workspace/githubReview/ReviewRail";
import { buildReviewModel } from "./workspace/githubReview/model";
import { anchored, applyThreadWrite, at, reviewThread } from "./workspace/githubReview/fixture";
import { ThreadWrites, type WriteAnswer } from "./workspace/githubReview/threadWrites";
import { GithubWritesContext, type GithubWritesValue } from "./workspace/githubReview/threadWritesContext";

const commands = vi.mocked(commandBindings);

vi.mock("../../bindings", () => {
  const ok = (data: unknown) => vi.fn(() => Promise.resolve({ status: "ok", data }));
  const listener = () => ({ listen: vi.fn(() => Promise.resolve(() => {})) });
  return {
    commands: {
      getSupportedLocalChatHarnesses: vi.fn(),
      createLocalChatSession: ok(null),
      sendLocalChatMessage: ok(null),
      interruptLocalChatTurn: ok(null),
      closeLocalChatSession: ok(null),
      checkReviewAnchorWorktree: ok(null),
      getProjects: ok([{ path: "/project", project_id: "project-1" }]),
      captureReviewAnchor: ok({ originalBlobId: "blob", originalCommitId: "commit", code: "selected\n" }),
      mapReviewThreads: ok([]),
      loadLocalChatSessionIndex: ok([]),
      listReviewThreads: ok([]),
      readReviewAnchor: ok("selected"),
      putReviewThread: ok(null),
    },
    events: Object.fromEntries(
      [
        "localChatTextEvent", "localChatSessionEndEvent", "localChatSessionErrorEvent",
        "localChatToolCallEvent", "localChatToolResultEvent", "localChatSessionInitEvent",
        "localChatTurnStartedEvent", "localChatSessionTitleEvent", "localChatSessionUsageEvent",
        "localChatFileChangeEvent", "permissionRequestEvent", "localChatSessionWarningEvent",
        "localChatCompactionEvent", "localChatAnnotationEvent", "reviewThreadChanged",
        "reviewThreadCatalogRecovered",
      ].map((name) => [name, listener()])
    ),
  };
});

const VIEWER = "octo-viewer";
const THREAD = "PRRT_kwDOsynthetic1";
const PR_URL = "https://github.com/example/demo-repo/pull/7";
const SCOPE = "example/demo-repo#7";
type Answer = "posted" | "forbidden" | "transient";

class World {
  threads: GithubReviewThread[] = [];
  sends: GithubThreadWrite[] = [];
  answers: Answer[] = [];
  private listeners = new Set<() => void>();
  private nodes = 0;
  subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    return () => { this.listeners.delete(listener); };
  };
  snapshot = () => this.threads;
  pr = (): GithubPrReviewThreads => ({
    repo: "example/demo-repo", prNumber: 7, pullRequestId: "PR_kwDOsynthetic7",
    viewerLogin: VIEWER, headOid: "1".repeat(40), baseOid: "2".repeat(40),
    threads: this.threads, truncated: false,
  });
  send(write: GithubThreadWrite): Promise<WriteAnswer> {
    this.sends.push(write);
    const answer = this.answers.shift() ?? "posted";
    const id = `PRRT_started${String(++this.nodes)}`;
    if (answer === "posted") {
      this.threads = applyThreadWrite(this.threads, write, VIEWER, id);
      this.listeners.forEach((l) => { l(); });
      return Promise.resolve({
        outcome: { ok: true, data: { threadId: write.kind === "start" ? id : write.threadId, commentId: write.kind === "reply" ? id : null } },
        threads: this.pr(),
      });
    }
    const kind: GithubFailure["kind"] = answer === "forbidden" ? "forbidden" : "other";
    return Promise.resolve({
      outcome: { ok: false, failure: { kind, message: "GitHub returned 502", retryAfterSecs: null } },
      threads: this.pr(),
    });
  }
}

let world = new World();
let store = new ThreadWrites();
let controller = new SelectionDiscussions();

function writesValue(threads: GithubReviewThread[]): GithubWritesValue {
  return {
    store, scope: SCOPE, worktreePath: "/A", pr: { number: 7, url: PR_URL }, viewer: VIEWER,
    threads: { ...world.pr(), threads },
    port: (posted) => ({ scope: SCOPE, shown: () => world.pr(), send: (w) => world.send(w), reread: () => Promise.resolve(world.pr()), posted }),
  };
}

type Surface = "diff" | "rail";

function ThreadSurface({ surface }: { surface: Surface }) {
  const threads = useSyncExternalStore(world.subscribe, world.snapshot);
  const [open, setOpen] = useState(false);
  const model = buildReviewModel(7, threads, threads.map((t) => at(t.id, anchored(1))), false);
  const placed = required(model.byThread.get(THREAD));
  return (
    <GithubWritesContext.Provider value={writesValue(threads)}>
      {surface === "diff" ? (
        open ? (
          <GithubThreadGroup label="GitHub threads on line 1" threads={[placed]} onClose={() => { setOpen(false); }} />
        ) : (
          <button type="button" onClick={() => { setOpen(true); }}>Open thread</button>
        )
      ) : (
        <ReviewRail
          prNumber={7} model={model} loading={false} error={null}
          threads={{ inline: open ? new Set([THREAD]) : new Set(), select: () => { setOpen(true); }, closeInline: () => { setOpen(false); } }}
          onClose={() => {}}
        />
      )}
    </GithubWritesContext.Provider>
  );
}

function renderSurface(surface: Surface) {
  return render(
    <SelectionDiscussionProvider
      controller={controller}
      worktreePath="/A" parentChatId="main-chat" projectPath="/project" harness="claude"
      onAttach={vi.fn()} githubThreads={world.threads}
    >
      <ThreadSurface surface={surface} />
    </SelectionDiscussionProvider>
  );
}

async function openCard(surface: Surface) {
  fireEvent.click(surface === "diff" ? screen.getByRole("button", { name: "Open thread" }) : screen.getByRole("button", { name: /^(line \d+|outdated)/ }));
  return screen.findByRole("region", { name: /^GitHub thread from alice/ });
}

beforeEach(() => {
  vi.clearAllMocks();
  useChatStore.getState().reset();
  world = new World();
  world.threads = [reviewThread(THREAD, { path: "a", line: 1, author: "alice", body: "Why retry here?" })];
  store = new ThreadWrites();
  controller = new SelectionDiscussions();
  commands.getSupportedLocalChatHarnesses.mockResolvedValue({ status: "ok", data: inlineDiscussionCatalog });
});
afterEach(() => { vi.useRealTimers(); });

describe.each<Surface>(["diff", "rail"])("GitHub thread card in %s", (surface) => {
  it("keeps a posted reply when resolve fails, and retries resolve once", async () => {
    renderSurface(surface);
    const card = await openCard(surface);
    fireEvent.click(within(card).getByRole("button", { name: "Reply on GitHub" }));
    fireEvent.change(screen.getByRole("textbox", { name: "Reply to alice on GitHub" }), { target: { value: "Fixed." } });

    world.answers = ["posted", "transient"];
    await act(async () => { fireEvent.click(within(card).getByRole("button", { name: "Reply and resolve" })); });
    expect(world.sends.map(({ kind }) => kind)).toEqual(["reply", "resolve"]);
    const alert = within(card).getByRole("alert");
    expect(alert).toHaveTextContent("Reply posted. Resolve failed.");

    await act(async () => { fireEvent.click(within(alert).getByRole("button", { name: "Retry resolve" })); });
    expect(world.sends.map(({ kind }) => kind)).toEqual(["reply", "resolve", "resolve"]);
    expect(required(world.threads[0]).resolved).toBe(true);
    expect(within(card).queryByRole("alert")).toBeNull();
  });

  it("offers no Retry after a 403 on resolve, only Resolve on GitHub", async () => {
    renderSurface(surface);
    const card = await openCard(surface);
    world.answers = ["forbidden"];
    await act(async () => { fireEvent.click(within(card).getByRole("button", { name: "Resolve" })); });
    const alert = within(card).getByRole("alert");
    expect(alert).toHaveTextContent("GitHub refused the resolve.");
    expect(within(alert).queryByRole("button", { name: /retry/i })).toBeNull();
    expect(within(alert).getByRole("button", { name: "Resolve on GitHub" })).toBeInTheDocument();
  });

  it("keeps a failed reply and restores it with Discard then Undo", async () => {
    renderSurface(surface);
    const card = await openCard(surface);
    fireEvent.click(within(card).getByRole("button", { name: "Reply on GitHub" }));
    const box = screen.getByRole("textbox", { name: "Reply to alice on GitHub" });
    fireEvent.change(box, { target: { value: "Thanks, fixed." } });
    world.answers = ["transient"];
    await act(async () => { fireEvent.click(within(card).getByRole("button", { name: "Reply on GitHub" })); });
    expect(box).toHaveValue("Thanks, fixed.");

    fireEvent.click(within(card).getByRole("button", { name: "Discard" }));
    expect(screen.queryByRole("textbox", { name: "Reply to alice on GitHub" })).toBeNull();
    fireEvent.click(within(card).getByRole("button", { name: "Undo" }));
    expect(screen.getByRole("textbox", { name: "Reply to alice on GitHub" })).toHaveValue("Thanks, fixed.");
  });
});
