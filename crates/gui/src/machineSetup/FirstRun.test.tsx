import { beforeEach, describe, expect, it, vi } from "vitest";
import { initializeProjectScope } from "../stores/projectSelection";
import { render, screen, testProjectScope, userEvent, waitFor, within } from "../test/test-utils";
import { cleanMachine, createFakeMachine, readyMachine, type FakeMachine } from "../test/fakeMachine";

const world = vi.hoisted(() => ({ machine: null as FakeMachine | null }));

vi.mock("../bindings", () => {
  const live = () => {
    if (!world.machine) throw new Error("no fake machine installed");
    return world.machine;
  };

  return {
    commands: new Proxy({}, {
      get: (_target, name: string) => (...args: unknown[]) => {
        return (live().commands as unknown as Partial<Record<string, (...a: unknown[]) => unknown>>)[name]?.(...args);
      },
    }),
    events: {
      localBackendProgressEvent: {
        listen: (...args: Parameters<FakeMachine["events"]["localBackendProgressEvent"]["listen"]>) =>
          live().events.localBackendProgressEvent.listen(...args),
      },
    },
  };
});

import { GuardedRoute, MachineGuard } from "./FirstRun";
import { MachineSetupChecklist } from "./MachineSetupChecklist";

function renderGuardedPage() {
  render(<GuardedRoute><h1>Tasks</h1></GuardedRoute>);
}

describe("first run in the app shell", () => {
  beforeEach(() => { initializeProjectScope(null); });

  it("moves from machine setup to adding the first project once the required rows are ready", async () => {
    world.machine = createFakeMachine(cleanMachine());
    renderGuardedPage();

    expect(await screen.findByRole("heading", { name: "Set up this machine" })).toBeInTheDocument();
    expect(screen.queryByRole("heading", { name: "Tasks" })).not.toBeInTheDocument();

    const backend = within(screen.getByTestId("machine-row-backend"));
    await userEvent.click(backend.getByRole("radio", { name: "Connect to an existing backend" }));
    await userEvent.type(backend.getByLabelText("API token"), "sac_token");
    await userEvent.click(backend.getByRole("button", { name: "Connect" }));

    expect(await screen.findByRole("heading", { name: "Add your first project" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Add project" })).toBeInTheDocument();
  });

  it("keeps the checklist on screen while it first checks the daemon after connecting", async () => {
    const machine = createFakeMachine(cleanMachine());
    const answerDaemon = machine.holdDaemonStatus();
    world.machine = machine;
    renderGuardedPage();

    const backend = within(await screen.findByTestId("machine-row-backend"));
    await userEvent.click(backend.getByRole("radio", { name: "Connect to an existing backend" }));
    await userEvent.type(backend.getByLabelText("API token"), "sac_token");
    await userEvent.click(backend.getByRole("button", { name: "Connect" }));
    await waitFor(() => { expect(screen.getByTestId("machine-row-backend-state")).toHaveTextContent("Ready"); });

    expect(screen.getByRole("heading", { name: "Set up this machine" })).toBeInTheDocument();
    expect(screen.queryByText("Checking this machine…")).not.toBeInTheDocument();

    answerDaemon();
    expect(await screen.findByRole("heading", { name: "Add your first project" })).toBeInTheDocument();
  });

  it("keeps the page open while it rechecks this computer after reconnecting the same account", async () => {
    const machine = createFakeMachine(readyMachine());
    world.machine = machine;
    render(<MachineGuard><h1>Settings</h1><MachineSetupChecklist /></MachineGuard>);

    const page = await screen.findByRole("heading", { name: "Settings" });
    const backend = within(screen.getByTestId("machine-row-backend"));
    await userEvent.click(backend.getByRole("button", { expanded: false }));

    const answerDaemon = machine.holdDaemonStatus();
    await userEvent.click(backend.getByRole("button", { name: "Connect" }));
    expect(page).toBeInTheDocument();

    answerDaemon();
    await waitFor(() => { expect(backend.getByRole("button", { name: "Connect" })).toBeEnabled(); });
    expect(page).toBeInTheDocument();
    expect(machine.registerCalls()).toBe(0);
  });

  it("keeps Settings open while another account registers this computer", async () => {
    const machine = createFakeMachine(readyMachine());
    world.machine = machine;
    render(<MachineGuard staysOpen><h1>Settings</h1><MachineSetupChecklist /></MachineGuard>);

    const page = await screen.findByRole("heading", { name: "Settings" });
    const backend = within(screen.getByTestId("machine-row-backend"));
    await userEvent.click(backend.getByRole("button", { expanded: false }));
    await userEvent.type(backend.getByLabelText("API token"), "account-b");
    await userEvent.click(backend.getByRole("button", { name: "Connect" }));

    await waitFor(() => { expect(machine.state.daemon.account).toBe("account-b"); });
    await waitFor(() => { expect(screen.getByTestId("machine-row-daemon-state")).toHaveTextContent("Ready"); });
    expect(page).toBeInTheDocument();
    expect(machine.registerCalls()).toBe(1);
  });

  it("keeps the checklist when stale managed binaries need a refresh", async () => {
    world.machine = createFakeMachine({ ...readyMachine(), staleTools: true, agents: { claude: false, codex: false } });
    initializeProjectScope(testProjectScope);
    renderGuardedPage();

    expect(await screen.findByRole("heading", { name: "Set up this machine" })).toBeInTheDocument();
    expect(screen.queryByRole("heading", { name: "Tasks" })).not.toBeInTheDocument();
    await waitFor(() => { expect(screen.getByTestId("machine-row-tools-state")).toHaveTextContent("Needs setup"); });
  });

  it("goes straight to the page when optional agents are missing on a ready machine", async () => {
    world.machine = createFakeMachine({ ...readyMachine(), agents: { claude: false, codex: false } });
    initializeProjectScope(testProjectScope);
    renderGuardedPage();

    expect(await screen.findByRole("heading", { name: "Tasks" })).toBeInTheDocument();
    expect(screen.queryByTestId("machine-setup-checklist")).not.toBeInTheDocument();
  });

  it("keeps the checklist while the backend is not connected, whatever else is ready", async () => {
    world.machine = createFakeMachine({ ...readyMachine(), backend: { url: "http://localhost:4000", token: false } });
    initializeProjectScope(testProjectScope);
    renderGuardedPage();

    expect(await screen.findByRole("heading", { name: "Set up this machine" })).toBeInTheDocument();
    await waitFor(() => { expect(screen.getByTestId("machine-row-tools-state")).toHaveTextContent("Ready"); });
    expect(screen.getByTestId("machine-row-backend-state")).toHaveTextContent("Needs setup");
  });

  it("keeps the checklist while this computer cannot be registered", async () => {
    world.machine = createFakeMachine({ ...readyMachine(), daemon: { endpoint: null, registrationError: "Backend unreachable" } });
    initializeProjectScope(testProjectScope);
    renderGuardedPage();

    expect(await screen.findByRole("heading", { name: "Set up this machine" })).toBeInTheDocument();
    await waitFor(() => { expect(screen.getByTestId("machine-row-backend-state")).toHaveTextContent("Ready"); });
    await waitFor(() => { expect(screen.getByTestId("machine-row-daemon-state")).toHaveTextContent("Failed"); });
  });
});
