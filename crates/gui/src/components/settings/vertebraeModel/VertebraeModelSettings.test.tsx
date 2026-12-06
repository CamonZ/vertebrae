import { beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import {
  commands,
  type VertebraeModelAction,
  type VertebraeModelSnapshot,
  type VertebraeModelStatus,
} from "../../../bindings";
import { VertebraeModelSettings } from "./VertebraeModelSettings";

const listeners = new Set<
  (event: { payload: VertebraeModelSnapshot }) => void
>();

vi.unmock("./useVertebraeModel");

vi.mock("../../../bindings", () => ({
  commands: {
    getVertebraeModel: vi.fn(),
    downloadVertebraeModel: vi.fn(),
    cancelVertebraeModelDownload: vi.fn(),
    deleteVertebraeModel: vi.fn(),
    setVertebraeModelPath: vi.fn(),
  },
  events: {
    vertebraeModelSnapshot: {
      listen: async (
        listener: (event: { payload: VertebraeModelSnapshot }) => void
      ) => {
        listeners.add(listener);
        return () => listeners.delete(listener);
      },
    },
  },
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn() }));

const SIZE = 1_108_233_052;

function snapshot(
  status: VertebraeModelStatus,
  actions: VertebraeModelAction[],
  local_path: string | null = null
): VertebraeModelSnapshot {
  return { status, actions, local_path, size_bytes: SIZE };
}

const absent = snapshot({ state: "not_downloaded" }, [
  "download",
  "choose_path",
]);

function loaded(data: VertebraeModelSnapshot) {
  return { status: "ok" as const, data };
}

function emit(next: VertebraeModelSnapshot) {
  act(() => listeners.forEach((listener) => listener({ payload: next })));
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((r) => (resolve = r));
  return { promise, resolve };
}

beforeEach(() => {
  listeners.clear();
  vi.mocked(commands.getVertebraeModel)
    .mockReset()
    .mockResolvedValue(loaded(absent));
  for (const command of [
    commands.downloadVertebraeModel,
    commands.cancelVertebraeModelDownload,
    commands.deleteVertebraeModel,
    commands.setVertebraeModelPath,
  ]) {
    vi.mocked(command).mockReset();
  }
});

describe("VertebraeModelSettings", () => {
  it("downloads on click, follows progress events, and ignores an initial load answered after an event", async () => {
    const load = deferred<ReturnType<typeof loaded>>();
    vi.mocked(commands.getVertebraeModel).mockReturnValue(load.promise);
    vi.mocked(commands.downloadVertebraeModel).mockResolvedValue({
      status: "ok",
      data: null,
    });
    render(<VertebraeModelSettings />);
    emit(absent);
    // The initial load answers after an event and is ignored.
    await act(async () =>
      load.resolve(
        loaded(snapshot({ state: "failed", reason: "stale" }, ["download"]))
      )
    );
    expect(await screen.findByText("Not downloaded")).toBeTruthy();
    expect(screen.getByText("1.1 GB from Hugging Face")).toBeTruthy();
    expect(commands.downloadVertebraeModel).not.toHaveBeenCalled();

    await userEvent.click(screen.getByRole("button", { name: "Download" }));
    expect(commands.downloadVertebraeModel).toHaveBeenCalledTimes(1);
    emit(
      snapshot(
        { state: "downloading", downloaded_bytes: 0, total_bytes: SIZE },
        ["cancel"]
      )
    );
    emit(
      snapshot(
        { state: "downloading", downloaded_bytes: SIZE / 2, total_bytes: SIZE },
        ["cancel"]
      )
    );
    expect(screen.getByText("Downloading · 50%")).toBeTruthy();
    expect(screen.getByRole("progressbar").getAttribute("aria-valuenow")).toBe(
      "50"
    );
    expect(
      screen.getByRole("button", { name: "Cancel download" })
    ).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Download" })).toBeNull();
    expect(screen.getByLabelText("Local model folder")).toHaveProperty(
      "disabled",
      true
    );

    emit(
      snapshot(
        {
          state: "ready",
          directory: "/data/models/vertebrae/1811",
          source: "download",
        },
        ["delete", "choose_path"]
      )
    );
    expect(screen.getByText("Ready")).toBeTruthy();
    expect(screen.getByText("/data/models/vertebrae/1811")).toBeTruthy();
    expect(screen.queryByRole("progressbar")).toBeNull();

    vi.mocked(commands.deleteVertebraeModel).mockResolvedValue({
      status: "ok",
      data: null,
    });
    await userEvent.click(
      screen.getByRole("button", { name: "Delete download" })
    );
    expect(commands.deleteVertebraeModel).toHaveBeenCalledTimes(1);
    emit(absent);
    expect(screen.getByText("Not downloaded")).toBeTruthy();
  });

  it("names a failure, offers a retry, and reports a refused operation", async () => {
    vi.mocked(commands.getVertebraeModel).mockResolvedValue(
      loaded(
        snapshot(
          {
            state: "failed",
            reason:
              "heads.safetensors did not match its expected checksum and was discarded",
          },
          ["download", "delete", "choose_path"]
        )
      )
    );
    vi.mocked(commands.downloadVertebraeModel).mockResolvedValue({
      status: "error",
      error: {
        message: "Needs 1.1 GB of free disk space; 0.2 GB is available",
      },
    });
    render(<VertebraeModelSettings />);
    expect(
      await screen.findByText(/heads.safetensors did not match/)
    ).toBeTruthy();
    await userEvent.click(
      screen.getByRole("button", { name: "Retry download" })
    );
    expect((await screen.findByRole("alert")).textContent).toContain(
      "free disk space"
    );
  });

  it("uses a typed folder, rechecks it, and returns to the download", async () => {
    render(<VertebraeModelSettings />);
    const field = await screen.findByLabelText("Local model folder");
    await userEvent.type(field, "  /Volumes/models/vertebrae ");
    // A folder saved elsewhere does not overwrite what is being typed.
    emit(snapshot({ state: "checking" }, ["choose_path"], "/elsewhere"));
    expect(field).toHaveProperty("value", "  /Volumes/models/vertebrae ");

    vi.mocked(commands.setVertebraeModelPath).mockResolvedValueOnce({
      status: "error",
      error: { message: "Enter the full path of a folder" },
    });
    await userEvent.click(screen.getByRole("button", { name: "Use folder" }));
    expect((await screen.findByRole("alert")).textContent).toContain(
      "full path"
    );
    expect(field).toHaveProperty("value", "  /Volumes/models/vertebrae ");

    vi.mocked(commands.setVertebraeModelPath).mockResolvedValue({
      status: "ok",
      data: null,
    });
    await userEvent.click(screen.getByRole("button", { name: "Use folder" }));
    expect(commands.setVertebraeModelPath).toHaveBeenLastCalledWith(
      "/Volumes/models/vertebrae"
    );
    emit(
      snapshot(
        { state: "checking" },
        ["choose_path"],
        "/Volumes/models/vertebrae"
      )
    );
    expect(screen.getByText("Checking files")).toBeTruthy();
    expect(field).toHaveProperty("value", "/Volumes/models/vertebrae");

    emit(
      snapshot(
        { state: "failed", reason: "heads_manifest.json is missing" },
        ["choose_path"],
        "/Volumes/models/vertebrae"
      )
    );
    expect(screen.getByText("heads_manifest.json is missing")).toBeTruthy();
    expect(screen.queryByRole("button", { name: /download$/i })).toBeNull();
    await userEvent.click(
      screen.getByRole("button", { name: "Check folder again" })
    );
    expect(commands.setVertebraeModelPath).toHaveBeenLastCalledWith(
      "/Volumes/models/vertebrae"
    );
    await userEvent.click(
      screen.getByRole("button", { name: "Use the download instead" })
    );
    expect(commands.setVertebraeModelPath).toHaveBeenLastCalledWith(null);
  });

  it("offers exactly the operations the snapshot allows", () =>
    hegel.testAsync(
      async (tc) => {
        const actions = (
          ["download", "cancel", "delete", "choose_path"] as const
        ).filter(() => tc.draw(gs.booleans()));
        const failed = tc.draw(gs.booleans());
        const status: VertebraeModelStatus = failed
          ? { state: "failed", reason: "x" }
          : { state: "not_downloaded" };
        vi.mocked(commands.getVertebraeModel).mockResolvedValue(
          loaded(snapshot(status, [...actions]))
        );
        render(<VertebraeModelSettings />);
        await screen.findByText(failed ? "Failed" : "Not downloaded");
        const present = (name: string) =>
          screen.queryByRole("button", { name }) !== null;
        expect(present(failed ? "Retry download" : "Download")).toBe(
          actions.includes("download")
        );
        expect(present("Cancel download")).toBe(actions.includes("cancel"));
        expect(present("Delete download")).toBe(actions.includes("delete"));
        expect(screen.getByLabelText("Local model folder")).toHaveProperty(
          "disabled",
          !actions.includes("choose_path")
        );
        cleanup();
      },
      { testCases: 25 }
    ));
});
