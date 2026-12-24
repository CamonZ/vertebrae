import { phaseOf } from "../../chat/chatSession";
import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import { commands } from "../../bindings";
import { createLocalSession } from "../../chat/openChat";
import { knownWorkingDir, sessionLaunchInput } from "../../hooks/localChatLaunch";
import { lookupChat, useChatStore } from "../../stores/chatStore";
import { normalizeLocalChatSession, toIndexEntry } from "../../utils/localChatIndex";
import { CheckoutPicker } from "./CheckoutPicker";
import { selectCheckout } from "./selectCheckout";

const main = { path: "/main", branch: "trunk" };
const linked = { path: "/linked", branch: "topic" };
const gone = { path: "/gone", branch: "old" };

afterEach(() => {
  vi.restoreAllMocks();
  useChatStore.setState({ sessions: {} });
});

test.each(["claude", "codex", "acp"] as const)("restores both %s targets without sending or losing identity", async (harness) => {
  const session = {
    ...createLocalSession("history", gone.path), harness, providerResumeId: "resume",
    providerId: "profile", association: { taskId: "ticket" }, queuedMessages: ["pending"], queuePaused: true,
  };
  useChatStore.setState({ sessions: { [session.id]: session } });
  vi.spyOn(commands, "chatWorktreeChoices").mockResolvedValue({ choices: [main, linked], missing: false });
  const closeBackend = vi.fn();
  expect(await selectCheckout({ session, closeBackend }, linked.path)).toBe("");
  expect(closeBackend).not.toHaveBeenCalled();
  const saved = lookupChat(session.id);
  if (!saved) throw new Error("Missing session");
  expect(saved.queuedMessages).toEqual(["pending"]);
  const reopened = normalizeLocalChatSession(toIndexEntry(saved));
  if (!reopened) throw new Error("Missing session");
  expect(reopened.association).toMatchObject({ taskId: "ticket" });
  expect(sessionLaunchInput(reopened, "new", knownWorkingDir(reopened))).toMatchObject({
    harness, provider_id: "profile", provider_resume_id: "resume", working_dir: linked.path,
    recording_worktree: linked.path, recording_branch: linked.branch, initial_prompt: null,
  });
});

test.each([[gone, main], [main, gone], [gone, gone]])("warns for stale execution or recording and revalidates", async (execution, recording) => {
  const session = createLocalSession("history", execution.path, recording);
  useChatStore.setState({ sessions: { [session.id]: session } });
  const inventory = vi.spyOn(commands, "chatWorktreeChoices").mockResolvedValue({ choices: [main, linked], missing: true });
  const props = { session, closeBackend: vi.fn() };
  render(<CheckoutPicker {...props} />);
  const button = await screen.findByRole("button", { name: /Checkout unavailable/ });
  button.focus();
  expect(document.activeElement).toBe(button);
  const dialog = document.querySelector("dialog");
  if (!dialog) throw new Error("Missing picker");
  dialog.showModal = () => { dialog.open = true; };
  dialog.close = () => { dialog.open = false; };
  fireEvent.click(button);
  fireEvent.click(screen.getByText("Cancel"));
  expect(useChatStore.getState().sessions[session.id]).toBe(session);
  fireEvent.click(button);
  const choice = await screen.findByText(/topic/);
  inventory.mockResolvedValue({ choices: [main], missing: true });
  fireEvent.click(choice);
  await screen.findByText(/Choose another worktree/);
  expect(await selectCheckout(props, "/foreign")).toContain("unavailable");
  expect(useChatStore.getState().sessions[session.id]).toBe(session);
});

test("an active or concurrently changed conversation cannot be retargeted", async () => {
  const session = createLocalSession("busy", main.path, main);
  const closeBackend = vi.fn();
  vi.spyOn(commands, "chatWorktreeChoices").mockResolvedValue({ choices: [main, linked], missing: false });
  const running = { ...session, phase: { ...phaseOf(session), kind: "streaming" as const, backend: "live", turn: { phase: "active" as const, turnId: "turn", localId: "local" } } };
  useChatStore.setState({ sessions: { [session.id]: running } });
  expect(await selectCheckout({ session: running, closeBackend }, linked.path)).toContain("changed");
  expect(await selectCheckout({ session, closeBackend }, linked.path)).toContain("changed");
  expect(closeBackend).not.toHaveBeenCalled();
  expect(useChatStore.getState().sessions[session.id]).toBe(running);
});

test("only explicit fresh-session consent clears the resume ID after a failure", async () => {
  const session = { ...createLocalSession("failed", main.path, main), providerResumeId: "resume" };
  useChatStore.setState({ sessions: { [session.id]: session } });
  vi.spyOn(commands, "chatWorktreeChoices").mockResolvedValue({ choices: [main, linked], missing: false });
  const closeBackend = vi.fn();
  await selectCheckout({ session, closeBackend }, linked.path);
  const selected = lookupChat(session.id);
  if (!selected) throw new Error("Missing session");
  expect(selected.providerResumeId).toBe("resume");
  const failed = { ...selected, phase: { ...phaseOf(selected), kind: "error" as const, error: "Cannot resume" } };
  useChatStore.setState({ sessions: { [session.id]: failed } });
  await selectCheckout({ session: failed, closeBackend }, linked.path, true);
  expect(useChatStore.getState().sessions[session.id]).toMatchObject({
    providerResumeId: null, association: { freshProvider: true, worktreePath: linked.path },
  });
});

test.each(["non-Git", "multiple repositories", "IPC failure"])("%s leaves the normal header without a warning", async (kind) => {
  const session = createLocalSession("healthy", "/container");
  const load = vi.spyOn(commands, "chatWorktreeChoices").mockResolvedValue(null);
  if (kind === "IPC failure") load.mockRejectedValue(new Error("offline"));
  await act(async () => { render(<CheckoutPicker session={session} closeBackend={vi.fn()} />); await Promise.resolve(); });
  expect(load).toHaveBeenCalled();
  expect(screen.queryByText(/Checkout unavailable|⚠ Choose worktree/)).toBeNull();
  expect(screen.queryByRole("button")).toBeNull();
});

test.each(["/container", "/symlink"])("a live %s outside canonical Git paths is healthy", async (path) => {
  const session = createLocalSession("healthy", path, main);
  const load = vi.spyOn(commands, "chatWorktreeChoices").mockResolvedValue({ choices: [main], missing: false });
  render(<CheckoutPicker session={session} closeBackend={vi.fn()} />);
  await screen.findByRole("button", { name: /Choose worktree:/ });
  expect(load).toHaveBeenCalledWith(path, main.path, path, main.path);
  expect(screen.queryByText(/Checkout unavailable|⚠ Choose worktree/)).toBeNull();
});
