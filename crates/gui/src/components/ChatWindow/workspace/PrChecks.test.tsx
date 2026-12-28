import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { openUrl } from "@tauri-apps/plugin-opener";
import { commands as commandBindings, type GithubPrCheck } from "../../../bindings";
import { useChecksFreshness, useCheckWrites, useWorktreePr } from "../../../hooks/useWorktreePr";
import { remoteFilter } from "../../../query/githubPrQueries";
import { queryClient } from "../../../query/queryClient";
import { REPO, addPr, chatSession, fakeGithub, installFakeGithub, linkedPr, pollWatchedPrsNow, prLink, pullRequest, resetFakeGithub, seedChats, type FakeGithub } from "../../../test/fakeGithub";
import { required } from "../../../test/required";
import { ChatHeaderPrChip } from "../GithubPr";
import { ChecksRefreshLine, PrChecksDrawer } from "./PrChecks";
import { viewChecks } from "./prChecksView";

const commands = vi.mocked(commandBindings);
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: vi.fn().mockResolvedValue(undefined) }));
vi.mock("../../../bindings", () => ({ commands: { resolveWorktreeGithub: vi.fn(), pollGithubPrs: vi.fn(), listGithubOpenPrs: vi.fn(), getGithubPr: vi.fn(), rerunGithubPrCheck: vi.fn(), cancelGithubPrCheck: vi.fn(), getWorktreePublishedHead: vi.fn() } }));
const { pollGithubPrs: poll, rerunGithubPrCheck: rerun, cancelGithubPrCheck: cancel } = commands;
const [WT, BR, PR] = ["/wt/a", "feature/retry", pullRequest(482, { title: "Reset retry budget", updatedAt: null })];
const ok = <T,>(data: T) => ({ status: "ok" as const, data });
const check = (id: string, name: string, status: GithubPrCheck["status"], ov: Partial<GithubPrCheck> = {}): GithubPrCheck => ({
  id, name, provider: "GitHub Actions", status, outcome: status === "failed" ? "failure" : status === "passed" ? "success" : null,
  startedAt: null, completedAt: null, url: `https://github.com/${REPO}/actions/runs/1/job/${id.slice(4)}`,
  summary: null, failedStep: null, actionsJob: true, actionsRun: "4100",
  rerun: status === "failed" ? "allowed" : "not_applicable", cancel: status === "running" || status === "queued" ? "allowed" : "not_applicable", ...ov,
});
const CHECKS: GithubPrCheck[] = [
  check("run:11", "test (ubuntu)", "failed", { failedStep: "Run cargo test" }),
  check("run:12", "lint", "failed", { rerun: "no_permission" }),
  check("status:ci/ext", "external-ci", "failed", { provider: "External CI", actionsJob: false, actionsRun: null, rerun: "provider", url: "https://ci.example.test/build/7" }),
  check("run:13", "build", "running"), check("run:14", "docs", "queued", { actionsRun: "4200" }), check("run:15", "fmt", "passed"),
];
function HeaderChip() {
  const { linked, entry, counts } = useWorktreePr(WT, BR);
  return linked ? <ChatHeaderPrChip pr={linked} checks={entry.snapshot ? counts : null} /> : null;
}
function Checks() {
  const [open, setOpen] = useState(false);
  const { entry } = useWorktreePr(WT, BR);
  const { rerun, cancel } = useCheckWrites(WT, BR, entry);
  const { now, freshness } = useChecksFreshness(entry);
  return (
    <>
      <button type="button" onClick={() => { setOpen(!open); }}>Checks</button>
      <ChecksRefreshLine freshness={freshness} now={now} onRefresh={() => void queryClient.invalidateQueries(remoteFilter(entry))} />
      {open && entry.snapshot && (
        <PrChecksDrawer id="checks" prNumber={482} checks={viewChecks(entry)} truncated={false} now={now} onRerun={(id) => void rerun(id)} onCancel={(id) => void cancel(id)} />
      )}
    </>
  );
}

let world: FakeGithub;
function renderSurfaces(checks: GithubPrCheck[] = CHECKS) {
  addPr(world, PR, checks);
  seedChats(chatSession("chat", WT, BR, { link: prLink(WT, BR, linkedPr(PR)) }));
  return render(<><HeaderChip /><Checks /></>);
}
const toggle = () => { fireEvent.click(screen.getByRole("button", { name: "Checks" })); };
const openDrawer = async () => { await screen.findByTestId("chat-header-pr-checks"); toggle(); return screen.getByTestId("pr-checks-drawer"); };
const rowNamed = (drawer: HTMLElement, name: string) => required(within(drawer).getAllByTestId("pr-check-row").find((el) => within(el).queryByText(name)));

describe("PR checks in the drawer and chip", () => {
  beforeEach(() => { vi.clearAllMocks(); vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] }); world = fakeGithub(); installFakeGithub(commands, world); });
  afterEach(() => { resetFakeGithub(); vi.useRealTimers(); });

  it("shows consistent counts, ordering, and re-run/provider affordances", async () => {
    renderSurfaces([...CHECKS, check("run:19", "hold", "failed", { rerun: "run_in_progress" })]);
    expect(await screen.findByTestId("chat-header-pr-checks")).toHaveTextContent("4");
    expect(screen.getByTestId("chat-header-pr-chip").title).toContain("Checks: 4 failed, 1 running, 1 queued, 1 passed");
    expect(poll).toHaveBeenCalledTimes(1);

    const drawer = await openDrawer();
    expect(within(drawer).getAllByTestId("pr-check-row").map((r) => r.className.replace("pr-check is-", "")))
      .toEqual(["failed", "failed", "failed", "failed", "running", "queued", "passed"]);
    const allowed = rowNamed(drawer, "test (ubuntu)");
    expect(within(allowed).getByRole("button", { name: "Re-run test (ubuntu) on GitHub Actions" })).toBeInTheDocument();
    expect(within(allowed).getByText("Run cargo test")).toBeInTheDocument();
    expect(within(rowNamed(drawer, "lint")).getByText("No re-run access")).toBeInTheDocument();
    expect(within(rowNamed(drawer, "hold")).getByText("Re-run after the run finishes")).toBeInTheDocument();
    fireEvent.click(required(within(rowNamed(drawer, "external-ci")).getAllByRole("button", { name: /^Open / })[0]));
    expect(openUrl).toHaveBeenCalledWith("https://ci.example.test/build/7");
    expect(rerun).not.toHaveBeenCalled();
  });

  it("keeps an in-progress re-run across drawer close/reopen and queues on resolve", async () => {
    let accept: (v: { status: "ok"; data: null }) => void = () => {};
    rerun.mockReturnValue(new Promise((r) => (accept = r)));
    renderSurfaces();
    let drawer = await openDrawer();
    fireEvent.click(within(rowNamed(drawer, "test (ubuntu)")).getByRole("button", { name: "Re-run test (ubuntu) on GitHub Actions" }));
    await waitFor(() => { expect(rerun).toHaveBeenCalledExactlyOnceWith(WT, BR, REPO, 482, "run:11"); });
    toggle();
    drawer = await openDrawer();
    const pending = within(rowNamed(drawer, "test (ubuntu)")).getByRole("button", { name: "Re-run test (ubuntu) on GitHub Actions" });
    expect(pending).toHaveAttribute("aria-busy", "true");
    fireEvent.click(pending);
    expect(rerun).toHaveBeenCalledTimes(1);
    await act(async () => { accept(ok(null)); });
    await waitFor(() => { expect(rowNamed(screen.getByTestId("pr-checks-drawer"), "test (ubuntu)")).toHaveClass("is-queued"); });
    expect(screen.getByTestId("chat-header-pr-checks")).toHaveTextContent("2");
  });

  it("keeps last checks on failed refresh and recovers on Retry now", async () => {
    renderSurfaces();
    expect(await screen.findByText(/^Updated/)).toBeInTheDocument();
    poll.mockResolvedValueOnce({ status: "error", error: { kind: "rate_limited", message: "API rate limit exceeded", retryAfterSecs: 40 } });
    await act(async () => { await pollWatchedPrsNow(); });
    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent(/^Couldn’t refresh: GitHub rate limit reached · try again in 40s\.$/);
    fireEvent.click(screen.getByRole("button", { name: "Retry now" }));
    expect(await screen.findByText(/^Updated/)).toBeInTheDocument();
  });

  it("confirms run cancellation, dismisses on Escape, and cancels all run jobs", async () => {
    cancel.mockResolvedValue(ok(null));
    renderSurfaces([check("run:13", "build", "running"), check("run:16", "build (macos)", "queued"), check("run:17", "deploy", "running", { actionsRun: "4300", cancel: "no_permission" })]);
    const build = rowNamed(await openDrawer(), "build");
    const ask = () => within(build).getByRole("button", { name: "Cancel the workflow run of build" });
    fireEvent.click(ask());
    expect(within(build).getByText("Stop all 2 jobs in the run?")).toBeVisible();
    fireEvent.keyDown(within(build).getByRole("button", { name: "Keep running" }), { key: "Escape" });
    expect(within(build).queryByRole("group")).toBeNull();
    fireEvent.click(ask());
    await act(async () => { fireEvent.click(within(build).getByRole("button", { name: "Confirm: cancel the workflow run of build on GitHub Actions" })); });
    expect(cancel).toHaveBeenCalledExactlyOnceWith(WT, BR, REPO, 482, "run:13");
    await waitFor(() => { expect(rowNamed(screen.getByTestId("pr-checks-drawer"), "build")).toHaveTextContent("cancelling"); });
    expect(rowNamed(screen.getByTestId("pr-checks-drawer"), "build (macos)")).toHaveTextContent("cancelling");
  });
});
