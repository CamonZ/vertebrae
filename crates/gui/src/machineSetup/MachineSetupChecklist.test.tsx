import { StrictMode } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { act, render, screen, userEvent, waitFor, within } from "../test/test-utils";
import { chooseDropdownValue } from "../test/dropdown";
import { cleanMachine, createFakeMachine, FAKE_DAEMON_ID, readyMachine, type FakeMachine } from "../test/fakeMachine";

const world = vi.hoisted(() => ({ machine: null as FakeMachine | null }));

vi.mock("../bindings", () => {
  const live = () => {
    if (!world.machine) throw new Error("no fake machine installed");
    return world.machine;
  };

  return {
    commands: new Proxy({}, {
      get: (_target, name: string) => (...args: unknown[]) =>
        (live().commands as unknown as Partial<Record<string, (...a: unknown[]) => unknown>>)[name]?.(...args),
    }),
    events: {
      localBackendProgressEvent: {
        listen: (...args: Parameters<FakeMachine["events"]["localBackendProgressEvent"]["listen"]>) =>
          live().events.localBackendProgressEvent.listen(...args),
      },
    },
  };
});

import { MachineSetupChecklist } from "./MachineSetupChecklist";
import { useMachineReadiness } from "./useMachineSetup";

function ChecklistAfterReadiness({ show }: { show: boolean }) {
  const readiness = useMachineReadiness();
  return show ? <MachineSetupChecklist /> : <p>{readiness}</p>;
}

const row = (key: string) => screen.getByTestId(`machine-row-${key}`);
const rowState = (key: string) => screen.getByTestId(`machine-row-${key}-state`);

async function renderChecklist() {
  render(<MachineSetupChecklist />);
  await waitFor(() => {
    expect(rowState("assets")).not.toHaveTextContent("Checking");
    expect(rowState("daemon")).not.toHaveTextContent("Checking");
  });
}

describe("MachineSetupChecklist", () => {
  beforeEach(() => { world.machine = createFakeMachine(cleanMachine()); });

  it("installs every tool on its own, leaving only the backend choice", async () => {
    const machine = createFakeMachine(cleanMachine());
    world.machine = machine;
    await renderChecklist();

    await waitFor(() => { expect(rowState("tools")).toHaveTextContent("Ready"); });
    expect(machine.installCalls).toEqual([{ cli: true, daemon: true, gate: true, scorer: true }]);
    expect(within(row("backend")).getByRole("radio", { name: "Run it on this computer" })).toBeChecked();
    expect(row("daemon")).toHaveTextContent("Waits for the backend");

    const backend = within(row("backend"));
    await userEvent.click(backend.getByRole("radio", { name: "Connect to an existing backend" }));
    await userEvent.type(backend.getByLabelText("API token"), "sac_token");
    await userEvent.click(backend.getByRole("button", { name: "Connect" }));

    await waitFor(() => { expect(rowState("daemon")).toHaveTextContent("Ready"); });
    expect(row("daemon")).toHaveTextContent("Dev's MacBook Pro · running");
    expect(machine.registerCalls()).toBe(1);
    expect(machine.installCalls).toHaveLength(1);
  });

  it("tries a failed install once and again only when asked", async () => {
    const machine = createFakeMachine({ ...cleanMachine(), installError: "Permission denied" });
    world.machine = machine;
    await renderChecklist();

    const tools = within(row("tools"));
    expect(await tools.findByText("Permission denied")).toBeInTheDocument();
    expect(rowState("tools")).toHaveTextContent("Failed");
    expect(machine.installCalls).toHaveLength(1);

    delete machine.state.installError;
    await userEvent.click(tools.getByRole("button", { name: "Try again" }));

    await waitFor(() => { expect(rowState("tools")).toHaveTextContent("Ready"); });
    expect(machine.installCalls).toHaveLength(2);
  });

  it("provisions the local backend with progress in its row", async () => {
    await renderChecklist();

    const backend = within(row("backend"));
    expect(backend.getByRole("radio", { name: "Run it on this computer" })).toBeChecked();

    await userEvent.click(backend.getByRole("button", { name: "Start local backend" }));
    await waitFor(() => { expect(rowState("backend")).toHaveTextContent("Working"); });

    act(() => { world.machine?.emit({ stage: "migrating", message: "Migrating the database…" }); });
    expect(backend.getByRole("status")).toHaveTextContent("Migrating the database…");
    expect(backend.getByText("Migrate database")).toHaveAttribute("aria-current", "step");

    act(() => { world.machine?.finishLocalSetup(); });

    await waitFor(() => { expect(rowState("backend")).toHaveTextContent("Ready"); });
    expect(row("backend")).toHaveTextContent("Local, on Docker · http://127.0.0.1:4400");
  });

  it("shows the runtime diagnostic and finds the runtime once it is installed", async () => {
    if (world.machine) world.machine.state.runtimes = { docker: false, podman: false };
    await renderChecklist();

    const backend = within(row("backend"));
    expect(await backend.findByText(/docker is not installed/)).toBeInTheDocument();
    expect(backend.getByRole("button", { name: "Start local backend" })).toBeDisabled();

    if (world.machine) world.machine.state.runtimes = { docker: false, podman: true };
    await userEvent.click(backend.getByRole("button", { name: "Check again" }));
    chooseDropdownValue(await backend.findByLabelText("Container runtime"), "podman");

    await waitFor(() => { expect(backend.getByRole("button", { name: "Start local backend" })).toBeEnabled(); });
  });

  it("connects to an existing backend with a URL and token", async () => {
    await renderChecklist();

    const backend = within(row("backend"));
    await userEvent.click(backend.getByRole("radio", { name: "Connect to an existing backend" }));

    const url = backend.getByLabelText("Backend URL");
    await userEvent.clear(url);
    await userEvent.type(url, "https://backend.example.test");
    expect(backend.getByRole("button", { name: "Connect" })).toBeDisabled();

    await userEvent.type(backend.getByLabelText("API token"), "sac_token");
    await userEvent.click(backend.getByRole("button", { name: "Connect" }));

    await waitFor(() => { expect(rowState("backend")).toHaveTextContent("Ready"); });
    expect(row("backend")).toHaveTextContent("Existing backend · https://backend.example.test");
  });

  it("explains a missing agent without blocking the other rows", async () => {
    world.machine = createFakeMachine({ ...readyMachine(), agents: { claude: false, codex: true } });
    await renderChecklist();

    expect(rowState("tools")).toHaveTextContent("Ready");
    expect(rowState("backend")).toHaveTextContent("Ready");
    expect(rowState("agents")).toHaveTextContent("Ready");
    expect(row("agents")).toHaveTextContent("Codex found · Claude not found");

    await userEvent.click(within(row("agents")).getByRole("button", { expanded: false }));
    const claude = screen.getByTestId("machine-agent-claude");
    expect(claude).toHaveTextContent("Not found");
    expect(claude).toHaveTextContent("Install Claude Code, then sign in by running claude in a terminal.");
  });

  it("flags a failed skills install and recovers on retry", async () => {
    world.machine = createFakeMachine({ ...readyMachine(), assetsFail: true });
    await renderChecklist();

    expect(rowState("assets")).toHaveTextContent("Failed");

    const assets = within(row("assets"));
    expect(assets.getAllByText("Permission denied")).toHaveLength(2);

    await userEvent.click(assets.getByRole("button", { name: "Install again" }));
    await waitFor(() => { expect(rowState("assets")).toHaveTextContent("Ready"); });
    expect(row("assets")).toHaveTextContent("27 skill files · 41 agent-context docs");
  });

  it("waits to register until vtb-daemon is installed and a backend is connected", async () => {
    const machine = createFakeMachine({ ...cleanMachine(), tools: { cli: true, daemon: true, gate: true, scorer: false } });
    world.machine = machine;
    await renderChecklist();

    expect(rowState("daemon")).toHaveTextContent("Waiting");
    expect(row("daemon")).toHaveTextContent("Waits for the backend");
    expect(machine.registerCalls()).toBe(0);
  });

  it("registers this computer under the name the backend gave it, without asking", async () => {
    const machine = createFakeMachine({ ...readyMachine(), daemon: { endpoint: null, registrationError: null, takenName: true } });
    world.machine = machine;
    await renderChecklist();

    await waitFor(() => { expect(rowState("daemon")).toHaveTextContent("Ready"); });
    expect(machine.registerCalls()).toBe(1);
    expect(row("daemon")).toHaveTextContent("Dev's MacBook Pro 2 · running");

    const daemon = within(row("daemon"));
    await userEvent.click(daemon.getByRole("button", { expanded: false }));
    expect(daemon.getByText(FAKE_DAEMON_ID)).toBeInTheDocument();
    expect(daemon.getByRole("button", { name: "Open daemons" })).toBeInTheDocument();
  });

  it("moves a computer registered with another backend, and retries a failure only when asked", async () => {
    const machine = createFakeMachine({
      ...readyMachine(),
      daemon: { endpoint: "https://old.example.test", registrationError: "The backend rejected the enrollment token" },
    });
    world.machine = machine;
    await renderChecklist();

    const daemon = within(row("daemon"));
    expect(await daemon.findByText("The backend rejected the enrollment token")).toBeInTheDocument();
    expect(rowState("daemon")).toHaveTextContent("Failed");
    expect(machine.registerCalls()).toBe(1);

    machine.state.daemon.registrationError = null;
    await userEvent.click(daemon.getByRole("button", { name: "Try again" }));

    await waitFor(() => { expect(rowState("daemon")).toHaveTextContent("Ready"); });
    expect(machine.registerCalls()).toBe(2);
  });

  it("registers on its own after a failure once a new token is saved for the same backend", async () => {
    const machine = createFakeMachine({
      ...readyMachine(),
      daemon: { endpoint: null, registrationError: "The backend rejected the API token" },
    });
    world.machine = machine;
    await renderChecklist();
    await waitFor(() => { expect(rowState("daemon")).toHaveTextContent("Failed"); });

    const backend = within(row("backend"));
    await userEvent.click(backend.getByRole("button", { expanded: false }));
    machine.state.daemon.registrationError = null;
    await userEvent.type(backend.getByLabelText("API token"), "corrected");
    await userEvent.click(backend.getByRole("button", { name: "Connect" }));

    await waitFor(() => { expect(rowState("daemon")).toHaveTextContent("Ready"); });
    expect(machine.registerCalls()).toBe(2);
  });

  it("registers again for each account that signs in to the same backend", async () => {
    const machine = createFakeMachine(readyMachine());
    world.machine = machine;
    await renderChecklist();
    expect(machine.registerCalls()).toBe(0);

    const backend = within(row("backend"));
    await userEvent.click(backend.getByRole("button", { expanded: false }));
    for (const [calls, account] of ["account-b", "account-a", "account-b"].entries()) {
      const token = backend.getByLabelText("API token");
      await userEvent.clear(token);
      await userEvent.type(token, account);
      await userEvent.click(backend.getByRole("button", { name: "Connect" }));

      await waitFor(() => { expect(machine.registerCalls()).toBe(calls + 1); });
      await waitFor(() => { expect(rowState("daemon")).toHaveTextContent("Ready"); });
      expect(machine.state.daemon.account).toBe(account);
    }
  });

  it("does not call a registration ready while the backend cannot confirm it", async () => {
    const machine = createFakeMachine({ ...readyMachine(), backend: { ...readyMachine().backend, offline: true } });
    world.machine = machine;
    await renderChecklist();

    expect(rowState("daemon")).toHaveTextContent("Failed");
    expect(row("daemon")).toHaveTextContent("Could not confirm this registration");
    expect(row("daemon")).toHaveTextContent("Local chats keep working.");
    expect(machine.registerCalls()).toBe(0);

    machine.state.backend.offline = false;
    await userEvent.click(within(row("daemon")).getByRole("button", { name: "Check again" }));
    await waitFor(() => { expect(rowState("daemon")).toHaveTextContent("Ready"); });
    expect(machine.registerCalls()).toBe(0);
  });

  it("links a registration from before locations only when asked", async () => {
    const machine = createFakeMachine({
      ...readyMachine(),
      daemon: { endpoint: "http://localhost:4000", registrationError: null, unlinked: true },
    });
    world.machine = machine;
    await renderChecklist();
    expect(rowState("daemon")).toHaveTextContent("Ready");
    expect(machine.registerCalls()).toBe(0);

    const daemon = within(row("daemon"));
    await userEvent.click(daemon.getByRole("button", { expanded: false }));
    await userEvent.click(daemon.getByRole("button", { name: "Link this computer" }));

    await waitFor(() => { expect(daemon.queryByRole("button", { name: "Link this computer" })).not.toBeInTheDocument(); });
    expect(machine.registerCalls()).toBe(1);
    expect(rowState("daemon")).toHaveTextContent("Ready");
  });

  it("is ready without offering a link on a backend that has no locations", async () => {
    const machine = createFakeMachine({
      ...readyMachine(),
      daemon: { endpoint: "http://localhost:4000", registrationError: null, unlinked: true, backendLinks: false },
    });
    world.machine = machine;
    await renderChecklist();
    expect(rowState("daemon")).toHaveTextContent("Ready");
    expect(machine.registerCalls()).toBe(0);

    const daemon = within(row("daemon"));
    await userEvent.click(daemon.getByRole("button", { expanded: false }));
    expect(daemon.getByRole("button", { name: "Open daemons" })).toBeInTheDocument();
    expect(daemon.queryByRole("button", { name: "Link this computer" })).not.toBeInTheDocument();
  });

  it("keeps a failed daemon check until the user asks to check again", async () => {
    const statusError = "unrecognized subcommand 'enrollment-status'";
    const machine = createFakeMachine({ ...readyMachine(), daemon: { endpoint: null, registrationError: null, statusError } });
    world.machine = machine;
    const { unmount } = render(<MachineSetupChecklist />);
    await waitFor(() => { expect(rowState("daemon")).toHaveTextContent("Failed"); });

    unmount();
    render(<MachineSetupChecklist />);

    expect(rowState("daemon")).toHaveTextContent("Failed");
    expect(machine.statusCalls()).toBe(1);

    delete machine.state.daemon.statusError;
    await userEvent.click(within(row("daemon")).getByRole("button", { name: "Check again" }));
    await waitFor(() => { expect(rowState("daemon")).toHaveTextContent("Ready"); });
  });

  it("follows a registration that starts while the checklist mounts in strict mode", async () => {
    world.machine = createFakeMachine({ ...readyMachine(), daemon: { endpoint: null, registrationError: null } });
    const { rerender } = render(<StrictMode><ChecklistAfterReadiness show={false} /></StrictMode>);
    expect(await screen.findByText("needs_setup")).toBeInTheDocument();

    rerender(<StrictMode><ChecklistAfterReadiness show /></StrictMode>);

    await waitFor(() => { expect(rowState("daemon")).toHaveTextContent("Ready"); });
  });

  it("retries a stopped worktree daemon without offering login registration", async () => {
    const service = { loaded: false, worktree: true, error: "Startup failed" };
    const machine = createFakeMachine({ ...readyMachine(), service });
    world.machine = machine;
    await renderChecklist();

    await waitFor(() => { expect(rowState("daemon")).toHaveTextContent("Failed"); });
    expect(row("daemon")).toHaveTextContent("worktree daemon stopped");
    expect(row("daemon")).not.toHaveTextContent(/login/i);

    delete machine.state.service.error;
    await userEvent.click(within(row("daemon")).getByRole("button", { name: "Try again" }));

    await waitFor(() => { expect(row("daemon")).toHaveTextContent("Dev's MacBook Pro · running"); });
    expect(machine.serviceCalls()).toBe(2);
  });

  it("sets a registered daemon to start at login", async () => {
    const machine = createFakeMachine({ ...readyMachine(), service: { loaded: false } });
    world.machine = machine;
    await renderChecklist();

    await waitFor(() => { expect(row("daemon")).toHaveTextContent("Dev's MacBook Pro · running"); });
    expect(machine.serviceCalls()).toBe(1);
    expect(machine.registerCalls()).toBe(0);
  });

  it("shows why the daemon could not be set to start at login and retries on request", async () => {
    const machine = createFakeMachine({ ...readyMachine(), service: { loaded: false, error: "launchctl refused the agent" } });
    world.machine = machine;
    await renderChecklist();

    const daemon = within(row("daemon"));
    await waitFor(() => { expect(rowState("daemon")).toHaveTextContent("Failed"); });
    expect(daemon.getByText("launchctl refused the agent")).toBeInTheDocument();
    expect(row("daemon")).toHaveTextContent("Dev's MacBook Pro · not started at login");

    delete machine.state.service.error;
    await userEvent.click(daemon.getByRole("button", { name: "Try again" }));

    await waitFor(() => { expect(row("daemon")).toHaveTextContent("Dev's MacBook Pro · running"); });
    expect(machine.serviceCalls()).toBe(2);
  });
});
