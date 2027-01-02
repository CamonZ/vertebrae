import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { UpdateProgress, UpdateStatus } from "../../bindings";
import { commands } from "../../bindings";
import { flushChatWorkspacePersistence } from "../../chat/chatWorkspacePersistence";
import { useRestartForUpdate, useUpdateNotices } from "../../hooks/useAppUpdate";
import { useNotificationStore } from "../../stores";
import { initialLocalBackendUpdateState } from "../../stores/localBackendUpdateStore";
import { EVERY_PROGRESS, OFFER, updateStatus } from "../../test/updateStatus";
import { resetApplicationNoticesForTests } from "../../utils/applicationNotice";
import { UpdatesSection } from "./UpdatesSection";

vi.mock("../../chat/chatWorkspacePersistence", () => ({
  flushChatWorkspacePersistence: vi.fn(),
}));

const ok = <T,>(data: T) => Promise.resolve({ status: "ok" as const, data });
const refuse = (message: string) =>
  Promise.resolve({ status: "error" as const, error: { kind: "other", message } });

/** The daemon, which the command line and other windows can change too. */
let daemon: UpdateStatus;
const version = OFFER.version;
/** A little more than the time between two looks at an idle daemon. */
const POLL_MS = 15_100;
const installUpdate = vi.spyOn(commands, "installUpdate");
const quitApplication = vi.spyOn(commands, "quitApplication");
const checkForUpdate = vi.spyOn(commands, "checkForUpdate");
const readStatus = vi.spyOn(commands, "updateStatus");

function App() {
  useUpdateNotices();
  useRestartForUpdate();
  const ignore = () => {};
  return (
    <UpdatesSection
      backend={initialLocalBackendUpdateState}
      onReviewBackend={ignore}
      onAdoptBackend={ignore}
      onCheckBackend={ignore}
    />
  );
}

async function open() {
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <App />
    </QueryClientProvider>
  );
  await pass(0);
}

const pass = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));
const click = (testId: string) =>
  userEvent
    .setup({ advanceTimers: (ms) => vi.advanceTimersByTimeAsync(ms) })
    .click(screen.getByTestId(testId));
const messages = () =>
  useNotificationStore.getState().notifications.map(({ message }) => message);

describe("UpdatesSection", () => {
  beforeEach(() => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    vi.clearAllMocks();
    resetApplicationNoticesForTests();
    useNotificationStore.setState({ notifications: [], isPanelOpen: false });
    vi.mocked(flushChatWorkspacePersistence).mockResolvedValue();

    daemon = updateStatus();
    readStatus.mockImplementation(() => ok(daemon));
    checkForUpdate.mockImplementation(() => ok(daemon));
    quitApplication.mockImplementation(() => ok(null));
    installUpdate.mockImplementation((wanted) => {
      const progress: UpdateProgress = {
        state: "downloading", version: wanted, received_bytes: 0, total_bytes: 90_000_000,
      };
      daemon = { ...daemon, progress };
      return ok(daemon);
    });
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it("goes from the check to one restart without another click", async () => {
    await open();
    expect(screen.getByTestId("settings-app-current")).toHaveTextContent(/0\.3\.0.*aaaaaaa/);
    expect(screen.getByTestId("settings-updates-current")).toBeVisible();

    daemon = updateStatus({ available: OFFER });
    await click("settings-check-for-update");
    await pass(0);
    expect(screen.queryByTestId("settings-updates-current")).toBeNull();
    expect(installUpdate).not.toHaveBeenCalled();

    await click("settings-install-update");
    await pass(0);
    expect(installUpdate.mock.calls).toEqual([[version, OFFER.build]]);
    expect(screen.queryByTestId("settings-install-update")).toBeNull();

    daemon = { ...daemon, progress: { state: "downloading", version, received_bytes: 45_000_000, total_bytes: 90_000_000 } };
    await pass(1_100);
    expect(screen.getByRole("progressbar")).toHaveAttribute("aria-valuenow", "50");

    daemon = { ...daemon, progress: { state: "installing", version } };
    await pass(1_100);
    expect(screen.getByTestId("settings-update-installing")).toBeVisible();

    // The daemon is replaced now, and does not answer.
    readStatus.mockImplementation(() => refuse("connection refused"));
    await pass(3_000);
    expect(quitApplication).not.toHaveBeenCalled();
    expect(screen.getByTestId("settings-updates-replacing")).toBeVisible();
    expect(screen.queryByRole("alert")).toBeNull();

    readStatus.mockImplementation(() => ok(daemon));
    daemon = updateStatus({ version, build: OFFER.build, progress: { state: "waiting", version, reason: "open_app" } });
    await pass(1_100);
    expect(screen.getByTestId("settings-update-restarting")).toBeVisible();
    await pass(5_000);
    expect(flushChatWorkspacePersistence).toHaveBeenCalledTimes(1);
    expect(quitApplication).toHaveBeenCalledTimes(1);
    expect(messages()).toHaveLength(1);
  });

  it("shows an update that the command line started, and its result", async () => {
    daemon = updateStatus({ available: OFFER });
    await open();
    expect(screen.getByTestId("settings-update-available")).toBeVisible();

    daemon = { ...daemon, progress: { state: "waiting", version, reason: "chat" } };
    await pass(POLL_MS);
    expect(screen.getByTestId("settings-update-waiting")).toHaveTextContent("running chats end");
    expect(screen.queryByTestId("settings-install-update")).toBeNull();

    daemon = updateStatus({ version, build: OFFER.build, progress: { state: "installed", version } });
    await pass(1_100);
    expect(screen.getByTestId("settings-app-current")).toHaveTextContent(/0\.4\.0.*bbbbbbb/);
    expect(screen.getByTestId("settings-updates-current")).toBeVisible();
    expect(installUpdate).not.toHaveBeenCalled();
  });

  it("follows the other update when its own request lost the race", async () => {
    daemon = updateStatus({ available: OFFER });
    await open();
    installUpdate.mockImplementation(() => refuse("Another update is not finished yet"));
    daemon = { ...daemon, progress: { state: "installing", version } };

    await click("settings-install-update");
    await pass(0);
    expect(screen.getByTestId("settings-update-action-failed")).toHaveTextContent("Another update is not finished yet");
    expect(screen.getByTestId("settings-update-installing")).toBeVisible();
  });

  it("stays open and says why until work can be saved", async () => {
    daemon = updateStatus({ version, progress: { state: "waiting", version, reason: "open_app" } });
    vi.mocked(flushChatWorkspacePersistence).mockRejectedValue(new Error("the disk is full"));
    await open();
    await pass(5_000);
    expect(screen.getByTestId("settings-update-restart-failed")).toHaveTextContent("could not be saved: the disk is full.");
    expect(messages()).toEqual([expect.stringContaining("the disk is full")]);
    expect(quitApplication).not.toHaveBeenCalled();

    vi.mocked(flushChatWorkspacePersistence).mockResolvedValue();
    await pass(2_100);
    expect(quitApplication).toHaveBeenCalledTimes(1);
    expect(screen.queryByTestId("settings-update-restart-failed")).toBeNull();
  });

  it("restarts only when that is all that is left, and names every failure", async () => {
    for (const progress of EVERY_PROGRESS) {
      vi.clearAllMocks();
      resetApplicationNoticesForTests();
      useNotificationStore.setState({ notifications: [] });
      daemon = updateStatus({ progress });
      await open();

      const restarts = progress.state === "waiting" && progress.reason === "open_app";
      expect(quitApplication, progress.state).toHaveBeenCalledTimes(restarts ? 1 : 0);

      const failed = ["failed", "rolled_back", "held"].includes(progress.state);
      expect(screen.queryAllByRole("alert"), progress.state).toHaveLength(failed ? 1 : 0);
      expect(messages(), progress.state).toHaveLength(failed ? 1 : 0);
      if (failed) {
        expect(screen.getByRole("alert")).toHaveTextContent("the disk is full");
        expect(messages()[0]).toContain("the disk is full");
      }
      cleanup();
    }
  });

  it("explains a daemon that cannot update, cannot check, or does not answer", async () => {
    daemon = updateStatus({ disabled: "This daemon is not a release" });
    await open();
    expect(screen.getByTestId("settings-updates-disabled")).toHaveTextContent("This daemon is not a release");
    expect(screen.getByTestId("settings-check-for-update")).toBeDisabled();

    daemon = updateStatus({ check_error: "no network" });
    await pass(POLL_MS);
    expect(screen.getByTestId("settings-update-check-failed")).toHaveTextContent("no network");
    expect(screen.queryByTestId("settings-updates-current")).toBeNull();

    // What was known stays while the daemon is replaced.
    readStatus.mockImplementation(() => refuse("connection refused"));
    await pass(POLL_MS);
    expect(screen.getByTestId("settings-updates-unavailable")).toHaveTextContent("connection refused");
    expect(screen.getByTestId("settings-app-current")).toHaveTextContent("0.3.0");
  });
});
