import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { commands as commandBindings } from "../../bindings";
import { useWorktreePr } from "../../hooks/useWorktreePr";
import { addPr, chatSession, fakeGithub, installFakeGithub, linkedPr, pollWatchedPrsNow, pullRequest, resetFakeGithub, seedChats, type FakeGithub } from "../../test/fakeGithub";
import { ChatHeader } from "./ChatHeader";
import { ChatHeaderPrChip } from "./GithubPr";

const commands = vi.mocked(commandBindings);
const resolveWorktreeGithub = vi.hoisted(() => vi.fn());
vi.mock("../../bindings", () => ({
  commands: {
    resolveWorktreeGithub, pollGithubPrs: vi.fn(), rerunGithubPrCheck: vi.fn(),
    cancelGithubPrCheck: vi.fn(), getWorktreePublishedHead: vi.fn(),
  },
}));

const BRANCH = "feature/retry";
const PR = pullRequest(482, { title: "Reset retry budget after success" });
let world: FakeGithub;

function Chip({ worktreePath, branch }: { worktreePath: string; branch: string }) {
  const { linked } = useWorktreePr(worktreePath, branch);
  return linked && <ChatHeaderPrChip pr={linked} />;
}
const chips = async () => (await screen.findAllByTestId("chat-header-pr-chip")).map((chip) => chip.textContent);

beforeEach(() => {
  vi.clearAllMocks();
  vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });
  world = fakeGithub();
  installFakeGithub(commands, world);
});
afterEach(() => { resetFakeGithub(); vi.useRealTimers(); });

it("finds a branch's pull request once per worktree and branch, and keeps it through a failed poll", async () => {
  addPr(world, PR);
  addPr(world, pullRequest(479, { headRef: "feature/other" }));
  seedChats(chatSession("main", "/wt/shared", BRANCH), chatSession("other", "/wt/shared", "feature/other"));
  render(<><Chip worktreePath="/wt/shared" branch={BRANCH} /><Chip worktreePath="/wt/shared" branch={BRANCH} /><Chip worktreePath="/wt/shared" branch="feature/other" /></>);
  await vi.waitFor(async () => { expect(await chips()).toEqual(["#482Open", "#482Open", "#479Open"]); });
  expect(resolveWorktreeGithub).toHaveBeenCalledTimes(2);

  world.failPoll = { kind: "other", message: "Network offline", retryAfterSecs: null };
  await act(async () => { await pollWatchedPrsNow(); });
  expect(await chips()).toHaveLength(3);
});

it("opens the branch's review from the chip, and is plain text without one", () => {
  const header = { label: "Chat", attention: { state: "idle", reason: null, since: null }, isClosing: false, canStopGeneration: false, onClearMessages: vi.fn(), onStopGeneration: vi.fn() } as const;
  const open = vi.fn();
  const review = { branch: BRANCH, open, opening: false, error: null };
  const view = render(<ChatHeader {...header} linkedPr={linkedPr(PR)} linkedPrOpenThreads={2} review={review} />);
  fireEvent.click(screen.getByRole("button", { name: /^PR #482 · Open · .* · 2 open threads\. Open review$/ }));
  expect(open).toHaveBeenCalledTimes(1);
  view.rerender(<ChatHeader {...header} linkedPr={linkedPr(PR, { title: "", state: null })} />);
  expect(screen.getByTestId("chat-header-pr-chip")).toHaveAttribute("title", "PR #482");
  expect(screen.queryByRole("button", { name: /review/i })).toBeNull();
});
