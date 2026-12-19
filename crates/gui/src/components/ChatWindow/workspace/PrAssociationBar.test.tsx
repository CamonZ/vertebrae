import { required } from "../../../test/required";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { openUrl } from "@tauri-apps/plugin-opener";
import { commands as commandBindings, type GithubErrorKind, type GithubPullRequest } from "../../../bindings";
import { useWorktreePr } from "../../../hooks/useWorktreePr";
import { linkedPullRequest } from "../../../query/githubPrView";
import {
  REPO, addPr, chatLink, chatSession, failure, fakeGithub, installFakeGithub,
  linkedPr, pollWatchedPrsNow, prLink, pullRequest, resetFakeGithub, seedChats, settle, type FakeGithub,
} from "../../../test/fakeGithub";
import { ChatHeader } from "../ChatHeader";
import { ChatHeaderPrChip } from "../GithubPr";
import { OPEN_PR_LIST_LIMIT } from "./ManualPrLink";
import { Bar } from "../../../test/prBar";
import { parsePrReference } from "./prReference";

const commands = vi.mocked(commandBindings);
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: vi.fn().mockResolvedValue(undefined) }));
vi.mock("../../../bindings", () => ({
  commands: {
    resolveWorktreeGithub: vi.fn(), pollGithubPrs: vi.fn(), listGithubOpenPrs: vi.fn(),
    getGithubPr: vi.fn(), rerunGithubPrCheck: vi.fn(), cancelGithubPrCheck: vi.fn(), getWorktreePublishedHead: vi.fn(),
  },
}));

const { resolveWorktreeGithub: resolve, pollGithubPrs: poll, listGithubOpenPrs: listOpen, getGithubPr: getPr } = commands;
const BRANCH = "feature/retry";
const PR_482 = pullRequest(482, { title: "Reset retry budget after success" });
const PR_479 = pullRequest(479, { title: "Retry budget experiments", state: "draft", headRepo: "bob/demo-repo", author: "bob" });
const ok = <T,>(data: T) => ({ status: "ok" as const, data });
const cmdErr = (msg: string, kind: GithubErrorKind = "other", retryAfterSecs: number | null = null) =>
  ({ status: "error" as const, error: failure(kind, msg, retryAfterSecs) });

function deferred<T>() {
  let done: (value: T) => void = () => {};
  const promise = new Promise<T>((r) => { done = r; });
  return { promise, resolve: done };
}

function HeaderConsumer({ worktreePath, branch = BRANCH }: { worktreePath: string; branch?: string | null }) {
  const pr = linkedPullRequest(useWorktreePr(worktreePath, branch).association);
  return pr ? <ChatHeaderPrChip pr={pr} /> : null;
}

let world: FakeGithub;
const resetWorld = () => { resetFakeGithub(); world = fakeGithub(); installFakeGithub(commands, world); };
const renderBar = (wt: string, branch = BRANCH) => { seedChats(chatSession("chat", wt, branch)); return render(<Bar worktreePath={wt} branch={branch} />); };
const tick = async () => { await act(async () => { await pollWatchedPrsNow(); }); await settle(); };
const openManual = async () => { fireEvent.click(await screen.findByRole("button", { name: "Link PR…" })); return screen.getByRole("textbox", { name: "Pull request number or URL" }); };
const openBtn = (n: number) => screen.findByRole("button", { name: `Open PR #${String(n)} on GitHub` });

describe("PrAssociationBar", () => {
  beforeEach(() => { vi.clearAllMocks(); vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] }); world = fakeGithub(); installFakeGithub(commands, world); });
  afterEach(() => { resetFakeGithub(); vi.useRealTimers(); });

  it("shows linked PR, opens URL, unlinks locally, and blocks non-http URLs", async () => {
    addPr(world, PR_482);
    const view = renderBar("/wt/a");
    fireEvent.click(await openBtn(482));
    expect(openUrl).toHaveBeenCalledWith(PR_482.url);
    fireEvent.click(screen.getByTestId("pr-actions-menu"));
    fireEvent.click(screen.getByTestId("pr-unlink-action"));
    expect(await screen.findByText(/No PR for/)).toBeInTheDocument();
    expect(chatLink("chat")?.pr).toBeNull();
    expect(screen.getByRole("button", { name: "Link PR…" })).toHaveFocus();
    view.unmount();

    resetWorld();
    const spy = vi.spyOn(console, "error").mockImplementation(() => {});
    addPr(world, { ...PR_482, url: "file:///etc/passwd" });
    renderBar("/wt/bad-url");
    expect(await screen.findByText("#482")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Open PR #482 on GitHub" })).not.toBeInTheDocument();
    spy.mockRestore();
  });

  it("handles ambiguous chooser navigation, serial linking, Keep unlinked, and single-fork warning", async () => {
    addPr(world, PR_482); addPr(world, PR_479);
    const pending = deferred<ReturnType<typeof ok<GithubPullRequest>>>();
    getPr.mockReturnValueOnce(pending.promise);
    const view = renderBar("/wt/ambig");
    expect(await screen.findByTestId("pr-ambiguous-chooser")).toBeInTheDocument();
    const rows = screen.getAllByRole("button", { name: /Link locally: #/ });
    fireEvent.keyDown(required(rows[0]), { key: "ArrowDown" });
    expect(rows[1]).toHaveFocus();
    fireEvent.click(required(rows[1]));
    await waitFor(() => expect(screen.getByRole("button", { name: "Keep unlinked" })).toHaveAttribute("aria-disabled", "true"));
    fireEvent.click(required(rows[0]));
    expect(getPr).toHaveBeenCalledTimes(1);
    await act(async () => { pending.resolve(ok(PR_479)); });
    expect(await openBtn(479)).toHaveFocus();
    expect(chatLink("chat")?.pr?.number).toBe(479);
    view.unmount();

    resetWorld(); addPr(world, PR_479);
    renderBar("/wt/single-fork");
    expect((await screen.findByTestId("pr-ambiguous-chooser")).parentElement).toHaveTextContent(/from fork bob\/demo-repo/);
    fireEvent.click(screen.getByRole("button", { name: "Keep unlinked" }));
    expect(await screen.findByText(/No PR for/)).toBeInTheDocument();
  });

  it("shares lookup per worktree+branch, never across branches, and supports read-only remote worktrees", async () => {
    addPr(world, PR_482); addPr(world, pullRequest(479, { headRef: "feature/other" }));
    seedChats(chatSession("main", "/wt/shared", BRANCH), chatSession("other", "/wt/shared", "feature/other"));
    const view = render(<><HeaderConsumer worktreePath="/wt/shared" /><Bar worktreePath="/wt/shared" branch={BRANCH} /><Bar worktreePath="/wt/shared" branch="feature/other" /></>);
    expect(await screen.findByTestId("chat-header-pr-chip")).toHaveTextContent("#482");
    expect(await openBtn(479)).toBeInTheDocument();
    expect(resolve).toHaveBeenCalledTimes(2);
    view.unmount();

    world.worktrees.set("/elsewhere/wt", { status: "not_applicable", branch: null, reason: "Not a git repository" });
    addPr(world, { ...PR_482, state: "merged" });
    seedChats(chatSession("synced", "/elsewhere/wt", BRANCH, { link: prLink("/elsewhere/wt", BRANCH, linkedPr(PR_482, { title: "", state: null }), null) }));
    render(<Bar worktreePath="/elsewhere/wt" branch={BRANCH} />);
    expect(await screen.findByText("Worktree not on this machine")).toBeInTheDocument();
    expect(await screen.findByText("Merged")).toBeInTheDocument();
    fireEvent.click(screen.getByTestId("pr-actions-menu"));
    expect(screen.queryByTestId("pr-unlink-action")).not.toBeInTheDocument();
  });

  it("keeps PR across failed polls, recovers via Retry now, and pauses polling on auth_expired", async () => {
    addPr(world, PR_482);
    const view = renderBar("/wt/poll");
    await openBtn(482); await settle();
    world.failPoll = failure("other", "Network offline");
    await tick();
    expect(await screen.findByRole("alert")).toHaveTextContent("Couldn’t refresh: Network offline");
    world.failPoll = null; addPr(world, { ...PR_482, state: "merged" });
    await tick();
    expect(screen.queryByText("Merged")).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Retry now" }));
    expect(await screen.findByText("Merged")).toBeInTheDocument();
    view.unmount();

    resetWorld(); world.failRemote.set(REPO, failure("auth_expired", "Bad credentials"));
    renderBar("/wt/expired");
    expect(await screen.findByText(/GitHub authentication expired/)).toBeInTheDocument();
    const polls = poll.mock.calls.length;
    await tick();
    expect(poll).toHaveBeenCalledTimes(polls);
  });

  it("validates manual entry, handles open-PR list truncation/retry, and shows recovery errors", async () => {
    const many = Array.from({ length: OPEN_PR_LIST_LIMIT + 2 }, (_, i) => pullRequest(500 + i));
    listOpen.mockRejectedValueOnce(new Error("Offline")).mockResolvedValueOnce(ok(many));
    getPr.mockResolvedValueOnce(cmdErr("raw", "rate_limited", 120)).mockResolvedValueOnce(cmdErr("other/repo is not a GitHub remote"));
    renderBar("/wt/manual");
    const input = await openManual();
    expect(await screen.findByText(/Couldn’t load open PRs: Offline/)).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    expect(await screen.findByText(new RegExp(`Showing ${String(OPEN_PR_LIST_LIMIT)} of ${String(many.length)}`))).toBeInTheDocument();
    fireEvent.change(input, { target: { value: "abc" } }); fireEvent.click(screen.getByRole("button", { name: "Link locally" }));
    expect(input).toHaveAttribute("aria-invalid", "true");
    fireEvent.change(input, { target: { value: "482" } }); fireEvent.click(screen.getByRole("button", { name: "Link locally" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("GitHub rate limit reached · try again in 2 min");
    fireEvent.change(input, { target: { value: "https://github.com/other/repo/pull/12" } }); fireEvent.click(screen.getByRole("button", { name: "Link locally" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("other/repo is not a GitHub remote");
    expect(getPr).toHaveBeenLastCalledWith("/wt/manual", BRANCH, "other/repo", 12);
    fireEvent.keyDown(input, { key: "Escape" }); expect(screen.queryByTestId("pr-manual-link-panel")).not.toBeInTheDocument();
  });

  it("prompts for newer PR after merge and hides not-applicable worktrees", async () => {
    seedChats(chatSession("chat", "/wt/merged", BRANCH, { link: prLink("/wt/merged", BRANCH, linkedPr({ ...PR_482, state: "merged" })) }));
    addPr(world, { ...PR_482, state: "merged" }); addPr(world, pullRequest(490, { title: "Follow-up" }));
    const view = render(<Bar worktreePath="/wt/merged" branch={BRANCH} />);
    fireEvent.click(within(await screen.findByTestId("pr-newer-prompt")).getByRole("button", { name: "Link #490" }));
    expect(await openBtn(490)).toBeInTheDocument();
    expect(chatLink("chat")?.pr?.number).toBe(490);
    view.unmount();

    world.worktrees.set("/wt/no-remote", { status: "not_applicable", branch: null, reason: "No remote" });
    renderBar("/wt/no-remote");
    await waitFor(() => expect(screen.queryByTestId("pr-association-bar")).not.toBeInTheDocument());
  });
});

describe("ChatHeader PR chip & parsePrReference", () => {
  it("renders interactive chip with open threads, static chip without handler, and unread title", () => {
    const header = { label: "Chat", attention: { state: "idle", reason: null, since: null }, isClosing: false, canStopGeneration: false, onClearMessages: vi.fn(), onStopGeneration: vi.fn() } as const;
    const onOpen = vi.fn();
    const view = render(<ChatHeader {...header} linkedPr={linkedPr(PR_482)} linkedPrOpenThreads={2} onOpenPrInChanges={onOpen} />);
    fireEvent.click(screen.getByRole("button", { name: /^PR #482 · Open · .* · 2 open threads\. Review in Changes$/ }));
    expect(onOpen).toHaveBeenCalledTimes(1);
    view.rerender(<ChatHeader {...header} linkedPr={linkedPr(PR_482, { title: "", state: null })} />);
    expect(screen.getByTestId("chat-header-pr-chip")).toHaveAttribute("title", "PR #482");
  });

  it.each([["482", true, 482, null], [" #0482 ", true, 482, null], [`https://github.com/${REPO}/pull/9#discussion`, true, 9, REPO], ["0", false, 0, null], [`https://github.com/${REPO}/issues/9`, false, 0, null]] as const)(
    "parsePrReference(%j) -> ok=%s",
    (input, isOk, number, repo) => {
      const parsed = parsePrReference(input, REPO);
      expect(parsed.ok).toBe(isOk);
      if (parsed.ok) expect(parsed).toEqual({ ok: true, number, repo });
    }
  );
});
