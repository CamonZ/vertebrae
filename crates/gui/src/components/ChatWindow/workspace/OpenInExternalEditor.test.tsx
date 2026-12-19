import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";
import { commands as commandBindings } from "../../../bindings";
import { usePreferencesStore } from "../../../stores/preferencesStore";
import { OpenInExternalEditor } from "./OpenInExternalEditor";

const commands = vi.mocked(commandBindings);
vi.mock("../../../bindings", () => ({ commands: { openLocalFile: vi.fn(), worktreeFileExists: vi.fn() } }));

beforeEach(() => {
  vi.resetAllMocks();
  usePreferencesStore.setState({ externalEditor: "command:code" });
  commands.openLocalFile.mockResolvedValue({ status: "ok", data: null });
  commands.worktreeFileExists.mockResolvedValue({ status: "ok", data: true });
});

it("forwards worktree, location, and editor setting, and surfaces launch errors", async () => {
  const view = render(<OpenInExternalEditor root="/main" path="src/a.ts" line={12} column={3} available />);
  await userEvent.click(screen.getByRole("button"));
  expect(commands.openLocalFile).toHaveBeenCalledExactlyOnceWith({ projectRoot: "/main", path: "src/a.ts", line: 12, column: 3, editor: "command:code" });
  usePreferencesStore.setState({ externalEditor: "" });
  commands.openLocalFile.mockResolvedValueOnce({ status: "error", error: { message: "Editor launch failed" } });
  view.rerender(<OpenInExternalEditor root="/feature" path="src/a.ts" line={7} available />);
  await userEvent.click(screen.getByRole("button"));
  expect(commands.openLocalFile).toHaveBeenLastCalledWith({ projectRoot: "/feature", path: "src/a.ts", line: 7, column: null, editor: null });
  expect(screen.getByRole("alert")).toHaveTextContent("Editor launch failed");
});

it("disables button when missing and clears availability errors when explicitly available", async () => {
  commands.worktreeFileExists.mockResolvedValueOnce({ status: "ok", data: false });
  const view = render(<OpenInExternalEditor root="/main" path="deleted.ts" />);
  await waitFor(() => { expect(commands.worktreeFileExists).toHaveBeenCalledWith("/main", "deleted.ts"); });
  expect(screen.getByRole("button")).toBeDisabled();
  expect(screen.getByRole("button")).toHaveAttribute("title", expect.stringContaining("unavailable"));
  commands.worktreeFileExists.mockResolvedValueOnce({ status: "error", error: { message: "Permission denied" } });
  view.rerender(<OpenInExternalEditor root="/feature" path="a.ts" />);
  expect(await screen.findByRole("alert")).toHaveTextContent("Permission denied");
  view.rerender(<OpenInExternalEditor root="/feature" path="a.ts" available />);
  expect(screen.getByRole("button")).toBeEnabled();
  expect(screen.queryByRole("alert")).not.toBeInTheDocument();
});

it("deduplicates in-flight launch and retires stale errors after file changes", async () => {
  let finish: (r: Awaited<ReturnType<typeof commands.openLocalFile>>) => void = () => {};
  commands.openLocalFile.mockReturnValueOnce(new Promise((r) => { finish = r; }));
  const view = render(<OpenInExternalEditor root="/feature" path="a.ts" available />);
  await userEvent.dblClick(screen.getByRole("button"));
  expect(commands.openLocalFile).toHaveBeenCalledTimes(1);
  view.rerender(<OpenInExternalEditor root="/main" path="b.ts" available />);
  await userEvent.click(screen.getByRole("button"));
  finish({ status: "error", error: { message: "Old file's editor failed" } });
  await waitFor(() => { expect(screen.getByRole("button")).toBeEnabled(); });
  expect(screen.queryByRole("alert")).not.toBeInTheDocument();
});
