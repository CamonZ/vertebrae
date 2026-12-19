import { beforeEach, describe, expect, it, vi } from "vitest";
import type { InstallationStatus } from "../bindings";
import { render, screen, userEvent, waitFor } from "../test/test-utils";

const mocks = vi.hoisted(() => ({
  installationStatus: vi.fn(),
  installComponents: vi.fn(),
  quitApplication: vi.fn(),
  hasProjectSelected: vi.fn(),
  navigate: vi.fn(),
}));

vi.mock("react-router-dom", async (importOriginal) => {
  const actual = await importOriginal<typeof import("react-router-dom")>();
  return { ...actual, useNavigate: () => mocks.navigate };
});
vi.mock("../bindings", () => ({
  commands: {
    installationStatus: (...a: unknown[]): unknown => mocks.installationStatus(...a),
    installComponents: (...a: unknown[]): unknown => mocks.installComponents(...a),
    quitApplication: (...a: unknown[]): unknown => mocks.quitApplication(...a),
    hasProjectSelected: (...a: unknown[]): unknown => mocks.hasProjectSelected(...a),
  },
}));

import { WelcomeInstallPage } from "./WelcomeInstallPage";

const comp = (name: string, installed = false, refresh = false) => ({
  installed_at_symlink: installed, needs_refresh: refresh, symlink_path: `/home/user/.local/bin/${name}`, on_path: installed,
});
const makeStatus = (overrides?: Partial<InstallationStatus>): InstallationStatus => ({
  cli: comp("vtb"), daemon: comp("vtb-daemon"), gate: comp("vtb-gate"), scorer: comp("vtb-scorer"),
  service: { kind: "not_loaded" }, ...overrides,
});

describe("WelcomeInstallPage", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mocks.installationStatus.mockResolvedValue({ status: "ok", data: makeStatus() });
    mocks.installComponents.mockResolvedValue({ status: "ok", data: makeStatus() });
    mocks.quitApplication.mockResolvedValue({ status: "ok", data: null });
    mocks.hasProjectSelected.mockResolvedValue({ status: "ok", data: false });
  });

  it("renders paths, optional badge, and default checked state", async () => {
    render(<WelcomeInstallPage />);
    expect(await screen.findByTestId("welcome-cli")).toHaveTextContent("/home/user/.local/bin/vtb");
    expect(screen.getByTestId("welcome-heading")).toHaveTextContent("Welcome to Vertebrae");
    expect(screen.getByTestId("welcome-scorer-optional")).toHaveTextContent("optional");
    expect(screen.queryByTestId("welcome-cli-optional")).toBeNull();
    for (const key of ["cli", "daemon", "gate", "scorer"]) {
      expect(screen.getByTestId(`welcome-${key}-checkbox`)).toBeChecked();
    }
  });

  it("disables current components, enables stale ones, and refreshes stale scorer", async () => {
    const user = userEvent.setup();
    mocks.installationStatus.mockResolvedValue({
      status: "ok",
      data: makeStatus({
        cli: comp("vtb", true, false), daemon: comp("vtb-daemon", true, false),
        gate: comp("vtb-gate", true, false), scorer: comp("vtb-scorer", true, true),
      }),
    });
    render(<WelcomeInstallPage />);

    const cli = await screen.findByTestId("welcome-cli-checkbox");
    expect(cli).not.toBeChecked();
    expect(cli).toBeDisabled();
    expect(screen.getByTestId("welcome-cli-already-installed")).toHaveTextContent("already installed");
    expect(screen.getByTestId("welcome-scorer-needs-refresh")).toHaveTextContent("update available");
    expect(screen.getByTestId("welcome-scorer-checkbox")).toBeChecked();

    await user.click(screen.getByTestId("welcome-install"));
    await waitFor(() => {
      expect(mocks.installComponents).toHaveBeenCalledWith({ cli: false, daemon: false, gate: false, scorer: true });
    });
  });

  it.each([
    [false, "/setup"],
    [true, "/"],
  ] as const)("installs selected components and navigates (hasProject=%s -> %s)", async (hasProject, target) => {
    mocks.hasProjectSelected.mockResolvedValue({ status: "ok", data: hasProject });
    const user = userEvent.setup();
    render(<WelcomeInstallPage />);

    await user.click(await screen.findByTestId("welcome-daemon-checkbox"));
    await user.click(screen.getByTestId("welcome-install"));
    await waitFor(() => {
      expect(mocks.installComponents).toHaveBeenCalledWith({ cli: true, daemon: false, gate: true, scorer: true });
    });
    expect(screen.getByTestId("welcome-success")).toBeInTheDocument();
    await waitFor(() => { expect(mocks.navigate).toHaveBeenCalledWith(target, { replace: true }); }, { timeout: 2500 });
  });

  it("quits on Cancel and displays inline install errors without navigating", async () => {
    const user = userEvent.setup();
    mocks.installComponents.mockResolvedValue({ status: "error", error: { message: "could not write to ~/.local/bin" } });
    render(<WelcomeInstallPage />);

    await user.click(await screen.findByTestId("welcome-cancel"));
    expect(mocks.quitApplication).toHaveBeenCalledTimes(1);
    await user.click(screen.getByTestId("welcome-install"));
    expect(await screen.findByTestId("welcome-error")).toHaveTextContent("could not write to ~/.local/bin");
    expect(mocks.navigate).not.toHaveBeenCalled();
  });
});
