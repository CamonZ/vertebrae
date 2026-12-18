import { act, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import { beforeEach, expect, it, vi } from "vitest";
import { commands as commandBindings } from "../../../bindings";
import { annotationWorktree } from "../../../chat/toolAnnotations";
import { useToolAnnotation } from "../../../hooks/useToolAnnotation";
import { useChatStore } from "../../../stores/chatStore";
import { TurnDocument, type TurnDocumentVersion } from "./TurnDocument";

const commands = vi.mocked(commandBindings);
vi.mock("../../../bindings", () => ({ commands: { readChatHistoryFile: vi.fn(), readWorktreeFile: vi.fn(), worktreeFileExists: vi.fn() } }));
vi.mock("./SourceEvidenceCode", () => ({ default: ({ source }: { source: { contents: string } }) => <pre>{source.contents}</pre> }));
vi.mock("./OpenInExternalEditor", () => ({ OpenInExternalEditor: () => <button>Open in external editor</button> }));
const target = { path: "a.ts", reveal: null, history: { sessionId: "chat", turnId: "one" } };

function Document({ checkout }: { checkout: string }) {
  const [version, setVersion] = useState<TurnDocumentVersion>("turn");
  const capture = useToolAnnotation("chat", '["turn","one"]', "worktree_history");
  const origin = useToolAnnotation("chat", '["turn","one"]', "worktree_origin");
  return <TurnDocument target={{ ...target, root: annotationWorktree(origin) ?? annotationWorktree(capture) ?? checkout }} version={version} onVersionChange={setVersion} onClose={() => {}} />;
}
const seedSession = (worktreePath?: string) => {
  useChatStore.setState({ sessions: { chat: { id: "chat", label: "test", harness: "codex", status: "open", backendSessionId: null, providerResumeId: null, messages: [],
    ...(worktreePath ? { association: { ticketId: null, ticketTitle: null, worktreePath, branch: "later", lastProcessedAt: null, processedAtCount: 0, awaitingWorktree: null, recentWorktrees: [] } } : {}) } } });
};
beforeEach(() => {
  vi.resetAllMocks(); useChatStore.setState({ sessions: {} });
  commands.readChatHistoryFile.mockResolvedValue({ status: "ok", data: { kind: "text", contents: "historical contents", revision: "old" } });
  commands.readWorktreeFile.mockResolvedValue({ status: "ok", data: { kind: "missing" } });
});

it("defaults to recorded turn and requires explicit switch to latest deleted file", async () => {
  render(<Document checkout="/feature" />);
  expect(await screen.findByText("historical contents")).toBeInTheDocument();
  expect(commands.readWorktreeFile).not.toHaveBeenCalled();
  expect(screen.queryByText("Open in external editor")).not.toBeInTheDocument();
  await userEvent.click(screen.getByRole("radio", { name: "Latest file" }));
  expect(await screen.findByText("This file no longer exists in its worktree.")).toBeInTheDocument();
  expect(commands.readWorktreeFile).toHaveBeenCalledExactlyOnceWith("/feature", "a.ts");
  await userEvent.click(screen.getByRole("radio", { name: "At this turn" }));
  expect(await screen.findByText("historical contents")).toBeInTheDocument();
});

it("ignores a late historical response after switching to latest", async () => {
  let finish: (v: Awaited<ReturnType<typeof commands.readChatHistoryFile>>) => void = () => {};
  commands.readChatHistoryFile.mockReturnValue(new Promise((r) => { finish = r; }));
  commands.readWorktreeFile.mockResolvedValue({ status: "ok", data: { kind: "text", contents: "latest contents", revision: "new" } });
  render(<Document checkout="/feature" />);
  await userEvent.click(screen.getByRole("radio", { name: "Latest file" }));
  expect(await screen.findByText("latest contents")).toBeInTheDocument();
  await act(async () => { finish({ status: "ok", data: { kind: "text", contents: "stale contents", revision: "old" } }); });
  expect(screen.getByText("latest contents")).toBeInTheDocument(); expect(screen.queryByText("stale contents")).not.toBeInTheDocument();
});

it.each([
  ["reject", () => commands.readChatHistoryFile.mockRejectedValueOnce(new Error("Storage unavailable")), "Storage unavailable"],
  ["error", () => commands.readChatHistoryFile.mockResolvedValueOnce({ status: "error", error: { message: "Repo unavailable" } }), "Repo unavailable"],
])("retries explicitly after a %s historical failure without falling back", async (_kind, fail, msg) => {
  fail(); render(<Document checkout="/feature" />);
  expect(await screen.findByText(msg)).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Retry" }));
  expect(await screen.findByText("historical contents")).toBeInTheDocument();
  expect(commands.readWorktreeFile).not.toHaveBeenCalled();
});

it.each([
  ["worktree_origin", "", "/later", { worktree: "/original", epoch: "e" }, true],
  ["worktree_history", "/stale", undefined, { worktree: "/original", state: "ready" }, false],
] as const)("follows %s annotation to original worktree without reading stale root", async (kind, checkout, assoc, payload, notCaptured) => {
  seedSession(assoc);
  if (notCaptured) commands.readChatHistoryFile.mockResolvedValue({ status: "ok", data: { error: { kind: "not_captured", message: "Capture pending", retryable: true } } });
  render(<Document checkout={checkout} />);
  await screen.findByText(notCaptured ? "Capture pending" : "historical contents");
  if (notCaptured) { await userEvent.click(screen.getByRole("radio", { name: "Latest file" })); expect(await screen.findByText("The original checkout was not recorded for this reference.")).toBeInTheDocument(); expect(commands.readWorktreeFile).not.toHaveBeenCalled(); }
  act(() => { useChatStore.getState().applyToolAnnotation("chat", { session_id: "chat", tool_id: "", subject: { kind: "turn", id: "one" }, kind, recorded_at: "now", payload }); });
  if (!notCaptured) await userEvent.click(screen.getByRole("radio", { name: "Latest file" }));
  await waitFor(() => { expect(commands.readWorktreeFile).toHaveBeenCalledWith("/original", "a.ts"); });
  expect(commands.readWorktreeFile).not.toHaveBeenCalledWith(assoc ?? checkout, expect.anything());
});
