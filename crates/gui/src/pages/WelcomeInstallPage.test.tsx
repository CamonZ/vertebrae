import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, waitFor, userEvent } from "../test/test-utils";
import type { InstallationStatus } from "../bindings";

const {
  mockInstallationStatus,
  mockInstallComponents,
  mockQuitApplication,
  mockHasProjectSelected,
  mockNavigate,
} = vi.hoisted(() => ({
  mockInstallationStatus: vi.fn(),
  mockInstallComponents: vi.fn(),
  mockQuitApplication: vi.fn(),
  mockHasProjectSelected: vi.fn(),
  mockNavigate: vi.fn(),
}));

vi.mock("react-router-dom", async (importOriginal) => {
  const actual = await importOriginal<typeof import("react-router-dom")>();
  return {
    ...actual,
    useNavigate: () => mockNavigate,
  };
});

vi.mock("../bindings", () => ({
  commands: {
    installationStatus: (...args: unknown[]) => mockInstallationStatus(...args),
    installComponents: (...args: unknown[]) => mockInstallComponents(...args),
    quitApplication: (...args: unknown[]) => mockQuitApplication(...args),
    hasProjectSelected: (...args: unknown[]) => mockHasProjectSelected(...args),
  },
}));

import { WelcomeInstallPage } from "./WelcomeInstallPage";

function makeStatus(overrides?: Partial<InstallationStatus>): InstallationStatus {
  return {
    cli: {
      installed_at_symlink: false,
      needs_refresh: false,
      symlink_path: "/home/user/.local/bin/vtb",
      on_path: false,
    },
    daemon: {
      installed_at_symlink: false,
      needs_refresh: false,
      symlink_path: "/home/user/.local/bin/vtb-daemon",
      on_path: false,
    },
    gate: {
      installed_at_symlink: false,
      needs_refresh: false,
      symlink_path: "/home/user/.local/bin/vtb-gate",
      on_path: false,
    },
    scorer: {
      installed_at_symlink: false,
      needs_refresh: false,
      symlink_path: "/home/user/.local/bin/vtb-scorer",
      on_path: false,
    },
    service: { kind: "not_loaded" },
    ...overrides,
  };
}

describe("WelcomeInstallPage", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mockInstallationStatus.mockResolvedValue({ status: "ok", data: makeStatus() });
    mockInstallComponents.mockResolvedValue({ status: "ok", data: makeStatus() });
    mockQuitApplication.mockResolvedValue({ status: "ok", data: null });
    mockHasProjectSelected.mockResolvedValue({ status: "ok", data: false });
  });

  it("exposes stable test ids for the page container and heading", async () => {
    render(<WelcomeInstallPage />);

    await waitFor(() => {
      expect(screen.getByTestId("welcome-page")).toBeInTheDocument();
    });
    expect(screen.getByTestId("welcome-heading")).toHaveTextContent(
      "Welcome to Vertebrae"
    );
  });

  it("renders the symlink target paths reported by installationStatus", async () => {
    render(<WelcomeInstallPage />);

    await waitFor(() => {
      expect(screen.getByTestId("welcome-cli")).toBeInTheDocument();
    });
    expect(screen.getByTestId("welcome-cli")).toHaveTextContent(
      "/home/user/.local/bin/vtb"
    );
    expect(screen.getByTestId("welcome-daemon")).toHaveTextContent(
      "/home/user/.local/bin/vtb-daemon"
    );
    expect(screen.getByTestId("welcome-gate")).toHaveTextContent(
      "/home/user/.local/bin/vtb-gate"
    );
    expect(screen.getByTestId("welcome-scorer")).toHaveTextContent(
      "/home/user/.local/bin/vtb-scorer"
    );

    expect(screen.getByTestId("welcome-scorer-optional")).toHaveTextContent(
      "optional"
    );
    for (const required of ["cli", "daemon", "gate"]) {
      expect(screen.queryByTestId(`welcome-${required}-optional`)).toBeNull();
    }
  });

  it("defaults all checkboxes ON when nothing is installed", async () => {
    render(<WelcomeInstallPage />);

    await waitFor(() => {
      expect(screen.getByTestId("welcome-cli-checkbox")).toBeInTheDocument();
    });
    expect(screen.getByTestId("welcome-cli-checkbox")).toBeChecked();
    expect(screen.getByTestId("welcome-daemon-checkbox")).toBeChecked();
    expect(screen.getByTestId("welcome-gate-checkbox")).toBeChecked();
    expect(screen.getByTestId("welcome-scorer-checkbox")).toBeChecked();
  });

  it("pre-checks OFF and disables a component already installed at the symlink", async () => {
    mockInstallationStatus.mockResolvedValue({
      status: "ok",
      data: makeStatus({
        cli: {
          installed_at_symlink: true,
          needs_refresh: false,
          symlink_path: "/home/user/.local/bin/vtb",
          on_path: true,
        },
      }),
    });

    render(<WelcomeInstallPage />);

    await waitFor(() => {
      expect(screen.getByTestId("welcome-cli-checkbox")).toBeInTheDocument();
    });
    const cliCheckbox = screen.getByTestId("welcome-cli-checkbox");
    expect(cliCheckbox).not.toBeChecked();
    expect(cliCheckbox).toBeDisabled();
    expect(
      screen.getByTestId("welcome-cli-already-installed")
    ).toHaveTextContent("already installed");
    // Other components, untouched, stay checked.
    expect(screen.getByTestId("welcome-daemon-checkbox")).toBeChecked();
    expect(screen.getByTestId("welcome-gate-checkbox")).toBeChecked();
  });

  it("pre-checks and enables a managed component that needs refresh", async () => {
    mockInstallationStatus.mockResolvedValue({
      status: "ok",
      data: makeStatus({
        cli: {
          installed_at_symlink: true,
          needs_refresh: true,
          symlink_path: "/home/user/.local/bin/vtb",
          on_path: true,
        },
      }),
    });

    render(<WelcomeInstallPage />);

    await waitFor(() => {
      expect(screen.getByTestId("welcome-cli-checkbox")).toBeInTheDocument();
    });
    const cliCheckbox = screen.getByTestId("welcome-cli-checkbox");
    expect(cliCheckbox).toBeChecked();
    expect(cliCheckbox).not.toBeDisabled();
    expect(screen.getByTestId("welcome-cli-needs-refresh")).toHaveTextContent(
      "update available"
    );
    expect(screen.queryByTestId("welcome-cli-already-installed")).toBeNull();
  });

  it("offers a stale scorer for refresh even when every other component is current", async () => {
    const current = (name: string) => ({
      installed_at_symlink: true,
      needs_refresh: false,
      symlink_path: `/home/user/.local/bin/${name}`,
      on_path: true,
    });
    const status = makeStatus({
      cli: current("vtb"),
      daemon: current("vtb-daemon"),
      gate: current("vtb-gate"),
      scorer: { ...current("vtb-scorer"), needs_refresh: true },
    });
    mockInstallationStatus.mockResolvedValue({ status: "ok", data: status });
    const user = userEvent.setup();

    render(<WelcomeInstallPage />);

    await waitFor(() => {
      expect(screen.getByTestId("welcome-scorer-checkbox")).toBeChecked();
    });
    expect(screen.getByTestId("welcome-gate-checkbox")).not.toBeChecked();
    expect(screen.getByTestId("welcome-install")).not.toBeDisabled();

    await user.click(screen.getByTestId("welcome-install"));
    await waitFor(() => {
      expect(mockInstallComponents).toHaveBeenCalledWith({
        cli: false,
        daemon: false,
        gate: false,
        scorer: true,
      });
    });
  });

  it("calls installComponents with the selected checkbox state and proceeds to /setup", async () => {
    const user = userEvent.setup();
    render(<WelcomeInstallPage />);

    await waitFor(() => {
      expect(screen.getByTestId("welcome-daemon-checkbox")).toBeInTheDocument();
    });
    // Uncheck the daemon so we install CLI only.
    await user.click(screen.getByTestId("welcome-daemon-checkbox"));
    await user.click(screen.getByTestId("welcome-install"));

    await waitFor(() => {
      expect(mockInstallComponents).toHaveBeenCalledWith({
        cli: true,
        daemon: false,
        gate: true,
        scorer: true,
      });
    });
    expect(screen.getByTestId("welcome-success")).toBeInTheDocument();

    await waitFor(
      () => {
        expect(mockNavigate).toHaveBeenCalledWith("/setup", { replace: true });
      },
      { timeout: 2500 }
    );
  });

  it("routes home after install when a project is already selected", async () => {
    mockHasProjectSelected.mockResolvedValue({ status: "ok", data: true });
    const user = userEvent.setup();
    render(<WelcomeInstallPage />);

    await waitFor(() => {
      expect(screen.getByTestId("welcome-install")).toBeInTheDocument();
    });
    await user.click(screen.getByTestId("welcome-install"));

    await waitFor(
      () => {
        expect(mockNavigate).toHaveBeenCalledWith("/", { replace: true });
      },
      { timeout: 2000 }
    );
  });

  it("quits the application on Cancel without navigating", async () => {
    const user = userEvent.setup();
    render(<WelcomeInstallPage />);

    await waitFor(() => {
      expect(screen.getByTestId("welcome-cancel")).toBeInTheDocument();
    });
    await user.click(screen.getByTestId("welcome-cancel"));

    await waitFor(() => {
      expect(mockQuitApplication).toHaveBeenCalledTimes(1);
    });
    expect(mockNavigate).not.toHaveBeenCalled();
  });

  it("renders install errors inline without navigating", async () => {
    mockInstallComponents.mockResolvedValue({
      status: "error",
      error: { message: "could not write to ~/.local/bin" },
    });
    const user = userEvent.setup();
    render(<WelcomeInstallPage />);

    await waitFor(() => {
      expect(screen.getByTestId("welcome-install")).toBeInTheDocument();
    });
    await user.click(screen.getByTestId("welcome-install"));

    await waitFor(() => {
      expect(screen.getByTestId("welcome-error")).toHaveTextContent(
        "could not write to ~/.local/bin"
      );
    });
    expect(mockNavigate).not.toHaveBeenCalled();
  });
});
