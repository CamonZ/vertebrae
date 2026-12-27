import { invoke } from "@tauri-apps/api/core";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { resetLocalServerClientForTests } from "../localServerClient";
import { createFakeMachine, readyMachine } from "../test/fakeMachine";
import { render, screen, waitFor } from "../test/test-utils";
import { MachineSetupChecklist } from "./MachineSetupChecklist";

const MISSING = "Local server descriptor unavailable at /ipc/local-server.json: No such file or directory (os error 2)";

beforeEach(() => {
  resetLocalServerClientForTests();
  const { commands } = createFakeMachine(readyMachine());
  const shell = new Map<string, () => Promise<unknown>>([
    ["installation_status", commands.installationStatus],
    ["machine_assets_status", commands.machineAssetsStatus],
    ["local_backend_runtimes", commands.localBackendRuntimes],
  ]);

  vi.mocked(invoke).mockImplementation(async (command) => {
    const answer = await shell.get(command)?.();
    // Tauri rejects with the serialized CommandError, not an Error.
    // eslint-disable-next-line @typescript-eslint/only-throw-error
    if (!answer) throw { message: MISSING };
    return (answer as { data: unknown }).data;
  });
});

afterEach(() => {
  vi.mocked(invoke).mockReset();
  resetLocalServerClientForTests();
});

it.each(["backend", "agents"])("says why the %s row failed when the connection file is missing", async (key) => {
  render(<MachineSetupChecklist />);

  await waitFor(() => {
    expect(screen.getByTestId(`machine-row-${key}-state`)).toHaveTextContent("Failed");
  });
  expect(screen.getByTestId(`machine-row-${key}`)).toHaveTextContent(MISSING);
  expect(invoke).toHaveBeenCalledWith("get_local_server_connection");
  expect(screen.queryByText(/\[object Object\]/)).not.toBeInTheDocument();
});
