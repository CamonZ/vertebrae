import { act, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { createMemoryRouter, RouterProvider } from "react-router-dom";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { commands, type ParakeetStatus } from "../../bindings";
import { PARAKEET_PATH } from "../../parakeetRoute";
import { FakeParakeet, parakeetDetails } from "../../test/fakeParakeet";
import { openExternalUrl } from "../../utils/openExternalUrl";
import { ParakeetPage } from "./ParakeetPage";

let native: FakeParakeet;

vi.mock("../../bindings", () => ({
  get commands() { return native.commands; },
  get events() { return native.events; },
}));
vi.mock("../../utils/openExternalUrl", () => ({ openExternalUrl: vi.fn() }));

async function openPage(from: string[] = ["/tasks"]) {
  const router = createMemoryRouter(
    [
      { path: PARAKEET_PATH, element: <ParakeetPage /> },
      { path: "*", element: <p>Elsewhere</p> },
    ],
    { initialEntries: [...from, PARAKEET_PATH] }
  );
  const view = render(<RouterProvider router={router} />);
  await screen.findByRole("heading", { name: "Download" });
  return { router, ...view };
}

const agreement = () => screen.getByRole("checkbox", { name: /I have read and accept the Creative Commons/ });
const button = (name: RegExp | string) => screen.getByRole("button", { name });
const change = (next: () => void) => { act(next); };

/** Tab until `target` has focus, as a keyboard user would reach it. */
async function tabTo(user: ReturnType<typeof userEvent.setup>, target: HTMLElement) {
  for (let presses = 0; presses < 20 && document.activeElement !== target; presses += 1) await user.tab();
  expect(target).toHaveFocus();
}

beforeEach(() => {
  native = new FakeParakeet();
  vi.mocked(openExternalUrl).mockClear();
});

describe("ParakeetPage", () => {
  it("shows the model, its terms and the exact license before any download", async () => {
    await openPage();
    for (const text of [
      parakeetDetails.name, parakeetDetails.version, parakeetDetails.source, parakeetDetails.attribution,
      parakeetDetails.terms.revision, "On this computer. Your audio is never uploaded.",
    ]) expect(screen.getByText(text)).toBeVisible();
    expect(screen.getAllByText("672 MB")).toHaveLength(2);
    expect(screen.getByRole("region", { name: "License terms" }).textContent).toBe(parakeetDetails.license_text);

    await userEvent.click(screen.getByRole("link", { name: "Read this license at its source" }));
    expect(openExternalUrl).toHaveBeenCalledWith(parakeetDetails.license_url);
    expect(agreement()).not.toBeChecked();
    expect(button(/Download model/)).toBeDisabled();
  });

  it.each(["Not now", "Back"])("leaves with '%s' without accepting or downloading", async (name) => {
    const { router } = await openPage();
    await userEvent.click(agreement());
    await userEvent.click(button(name));
    await waitFor(() => { expect(router.state.location.pathname).toBe("/tasks"); });
    expect(native.calls).toEqual([]);

    await act(() => router.navigate(PARAKEET_PATH));
    await screen.findByRole("heading", { name: "Download" });
    expect(agreement()).not.toBeChecked();
  });

  it("goes to Settings when it was opened directly", async () => {
    const { router } = await openPage([]);
    await userEvent.click(button("Back"));
    await waitFor(() => { expect(router.state.location.pathname).toBe("/settings"); });
  });

  it("records nothing on a visit", async () => {
    const { unmount } = await openPage();
    unmount();
    expect(native.calls).toEqual([]);
    expect(native.accepted).toBeNull();
  });

  it("downloads, cancels, retries and installs from the keyboard", async () => {
    const user = userEvent.setup();
    await openPage();
    await tabTo(user, screen.getByRole("region", { name: "License terms" }));
    await tabTo(user, agreement());
    await user.keyboard(" ");
    await tabTo(user, button(/Download model/));
    await user.keyboard("{Enter}");
    expect(native.calls).toEqual(["accept", "download"]);
    expect(native.accepted).toEqual(parakeetDetails.terms);

    expect(await screen.findByRole("status")).toHaveTextContent("Downloading");
    await waitFor(() => { expect(button("Cancel download")).toHaveFocus(); });
    change(() => { native.progress(50); });
    expect(screen.getByRole("progressbar", { name: "Speech model download" })).toHaveAttribute("aria-valuenow", "50");
    expect(screen.getByText("336 MB of 672 MB · 50%")).toBeVisible();
    expect(screen.getByRole("status").textContent).toBe("Downloading");

    await user.keyboard("{Enter}");
    expect(await screen.findByText("Not installed")).toBeVisible();
    expect(screen.queryByRole("checkbox")).toBeNull();
    expect(screen.getByText("You accepted this license for this version of the model.")).toBeVisible();
    await waitFor(() => { expect(button(/Download model/)).toHaveFocus(); });

    await user.keyboard("{Enter}");
    change(() => { native.become({ state: "failed", reason: "The connection was lost" }); });
    expect(screen.getByRole("status")).toHaveTextContent("Download failedThe connection was lost");
    await waitFor(() => { expect(button(/Retry download/)).toHaveFocus(); });
    await user.keyboard("{Enter}");
    expect(native.calls).toEqual(["accept", "download", "cancel", "download", "download"]);

    change(() => { native.become({ state: "verifying" }); });
    expect(screen.getByRole("status")).toHaveTextContent("Checking the download");
    change(() => { native.become({ state: "installed" }); });
    expect(screen.getByRole("status")).toHaveTextContent("Installed");
    expect(screen.queryByRole("button", { name: /download/i })).toBeNull();
    expect(screen.getByTestId("parakeet-install")).toHaveFocus();
  });

  it("shows a refused download and does not start one when the decision cannot be saved", async () => {
    vi.spyOn(native.commands, "acceptParakeetLicense").mockResolvedValue({
      status: "error", error: { message: "Could not save your license decision: disk full" },
    });
    await openPage();
    await userEvent.click(agreement());
    await userEvent.click(button(/Download model/));
    expect(await screen.findByRole("alert")).toHaveTextContent("disk full");
    expect(native.calls).toEqual([]);
    expect(button(/Download model/)).toBeEnabled();
  });

  it("leaves an open draft alone through every state of an install", async () => {
    const user = userEvent.setup();
    render(
      <>
        <textarea aria-label="Message" />
        <RouterProvider router={createMemoryRouter([{ path: "/", element: <ParakeetPage /> }])} />
      </>
    );
    await user.click(await screen.findByRole("checkbox"));
    await user.click(button(/Download model/));
    const draft = screen.getByRole("textbox", { name: "Message" });
    await user.click(draft);
    const states: ParakeetStatus[] = [
      { state: "downloading", downloaded_bytes: 1, total_bytes: 2 },
      { state: "failed", reason: "Needs 0.7 GB of free disk space; 0.1 GB is available" },
      { state: "downloading", downloaded_bytes: 1, total_bytes: 2 },
      { state: "not_installed" },
      { state: "verifying" },
      { state: "installed" },
    ];
    for (const status of states) {
      change(() => { native.become(status); });
      await user.keyboard("a");
      expect(draft).toHaveFocus();
    }
    expect(draft).toHaveValue("aaaaaa");
  });

  it("says why the page could not load", async () => {
    vi.spyOn(commands, "getParakeetDetails").mockResolvedValue({ status: "error", error: { message: "No data directory" } });
    render(<RouterProvider router={createMemoryRouter([{ path: "/", element: <ParakeetPage /> }])} />);
    expect(await screen.findByRole("alert")).toHaveTextContent("No data directory");
  });
});
