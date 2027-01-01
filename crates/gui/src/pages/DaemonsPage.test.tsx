import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { Daemon, DaemonEnrollmentMetadata, LocatedProject, ProjectLocations, Standing } from "../bindings";

const m = vi.hoisted(() => ({
  fleet: vi.fn(),
  detail: vi.fn(),
  enrollment: vi.fn(),
  projectLocations: vi.fn(),
  wsStatus: vi.fn(),
  mutations: vi.fn(),
  create: vi.fn(),
  rename: vi.fn(),
  setMax: vi.fn(),
  clearMax: vi.fn(),
  rotate: vi.fn(),
  unregister: vi.fn(),
  configStatus: vi.fn(),
}));

vi.mock("../bindings", () => ({ commands: { sacrumConfigStatus: (...a: unknown[]): unknown => m.configStatus(...a) } }));
vi.mock("../hooks/useDaemonFleet", () => ({ useDaemonFleet: (...a: unknown[]): unknown => m.fleet(...a) }));
vi.mock("../hooks/useDaemonDetail", () => ({
  useDaemonDetail: (...a: unknown[]): unknown => m.detail(...a),
  useDaemonEnrollmentMetadata: (): unknown => m.enrollment(),
}));
vi.mock("../hooks/useRevisionFreshness", () => ({ useRevisionFreshness: () => () => null }));
vi.mock("../hooks/useProjectLocations", () => ({
  useProjectLocations: (): unknown => m.projectLocations(),
  useSetProjectLocation: () => ({ isPending: false, error: null, mutate: vi.fn() }),
}));
vi.mock("../hooks/useWebSocketStatus", () => ({ useWebSocketStatus: (): unknown => m.wsStatus() }));
vi.mock("../hooks/useDaemonMutations", () => ({ useDaemonMutations: (...a: unknown[]): unknown => m.mutations(...a) }));
vi.mock("../hooks/useShellHeader", () => ({ useShellHeader: vi.fn() }));

import { DaemonsPage } from "./DaemonsPage";

const mkDaemon = (id: string, status: string, overrides: Partial<Daemon> = {}): Daemon =>
  ({ id, status, name: id, display_name: id, max_concurrency: null, enrolled_at: null, removed_at: null, inserted_at: null, updated_at: null, ...overrides }) as Daemon;

const active = mkDaemon("active-1", "active", { host: "alpha-host" });
const pending = mkDaemon("pending-1", "pending");
const unknown = mkDaemon("foreign-1", "paused");

const mkFleet = (overrides: Record<string, unknown> = {}) => ({
  daemons: [active, pending, unknown], isLoading: false, isRefreshing: false, error: null, errorKind: null, connectionId: "identity-a", refetch: vi.fn(), ...overrides,
});
const mkDetail = (data: Daemon | null) => ({
  data, isLoading: false, isRefreshing: false, error: null, errorKind: null, connectionId: "identity-a", refetch: vi.fn(),
});

const mkProjectLocations = () => {
  const locations: ProjectLocations["locations"] = [
    { id: "here", daemon_id: active.id, name: active.id, online: true, last_reported_at: null },
  ];
  const project = (id: string, name: string, standing: Standing | null): LocatedProject => ({
    id, name, slug: id, locations: [], requires_approval: true,
    checkouts: standing
      ? [{ location_id: "here", standing, policy: "allowed", discovered_at: null, reported_at: null }]
      : [],
  });
  const projects = [project("p1", "Alpha", "available"), project("p2", "Beta", "checkout_unusable"), project("p3", "Gamma", null)];
  return { data: { locations, projects }, isLoading: false, isRefreshing: false, error: null, errorKind: null, connectionId: "identity-a", refetch: vi.fn() };
};

describe("DaemonsPage", () => {
  it("counts a location's ready projects and lists all of them in its inspector", async () => {
    const user = userEvent.setup();
    render(<DaemonsPage />);
    expect(screen.getByTestId("daemon-row-projects-active-1")).toHaveTextContent("1/2 ready");
    expect(screen.getByTestId("daemon-row-projects-pending-1")).toHaveTextContent("—");

    await user.click(screen.getByTestId("daemon-row-active-1"));
    const section = within(screen.getByTestId("daemon-projects"));
    await user.click(section.getByRole("button", { name: /No checkout reported/ }));
    expect(section.getAllByRole("button", { name: / at active-1$/ }).map((control) => control.getAttribute("aria-label"))).toEqual([
      "Block Alpha at active-1", "Block Beta at active-1", "Allow Gamma at active-1",
    ]);

    await user.click(screen.getByTestId("daemon-row-pending-1"));
    expect(screen.queryByTestId("daemon-projects")).not.toBeInTheDocument();
  });

  beforeEach(() => {
    vi.clearAllMocks();
    m.fleet.mockReturnValue(mkFleet());
    m.detail.mockImplementation((id: string | null) => mkDetail(id === active.id ? active : id === pending.id ? pending : null));
    m.enrollment.mockReturnValue({ data: null, connectionId: "identity-a" });
    m.projectLocations.mockReturnValue(mkProjectLocations());
    m.wsStatus.mockReturnValue("connected");
    m.mutations.mockReturnValue({
      createDaemon: m.create, renameDaemon: m.rename, setDaemonMaxConcurrency: m.setMax,
      clearDaemonMaxConcurrency: m.clearMax, rotateDaemonCredentials: m.rotate, unregisterDaemon: m.unregister,
      isBusy: false, error: null,
    });
    m.create.mockResolvedValue({ daemon: mkDaemon("new-daemon", "pending"), enrollment_token: "sacrum_enrollment_token", expires_at: "2026-09-12T09:35:00Z" });
    m.rename.mockResolvedValue(mkDaemon(active.id, "active", { name: "rack-04", display_name: "rack-04" }));
    m.rotate.mockResolvedValue({ daemon: active, enrollment_token: "rotated_enrollment_token", expires_at: "2026-09-12T09:35:00Z" });
    m.unregister.mockResolvedValue(mkDaemon(active.id, "removed", { removed_at: "2026-09-12T10:00:00Z" }));
    m.configStatus.mockResolvedValue({ status: "ok", data: { url: "https://sacrum.example.com", config_path: null, config_exists: true, has_token: true } });
  });

  it.each(["active", "revoked"] as const)("shows recovery only for unusable refresh metadata (%s)", async (refreshStatus) => {
    const user = userEvent.setup();
    const now = Date.now();
    const metadata: DaemonEnrollmentMetadata = {
      daemon_id: active.id, status: "active", enrolled_at: new Date(now - 120_000).toISOString(),
      credentials: [
        { id: "a1", credential_kind: "access", status: "active", expires_at: new Date(now - 60_000).toISOString(), consumed_at: null, revoked_at: null, inserted_at: null, updated_at: null },
        { id: "r1", credential_kind: "refresh", status: refreshStatus, expires_at: new Date(now + 86_400_000).toISOString(), consumed_at: null, revoked_at: refreshStatus === "revoked" ? new Date(now).toISOString() : null, inserted_at: null, updated_at: null },
      ],
    };
    m.enrollment.mockReturnValue({ data: metadata, connectionId: "identity-a" });
    render(<DaemonsPage />);
    await user.click(screen.getByTestId("daemon-row-active-1"));

    if (refreshStatus === "active") {
      expect(screen.queryByTestId("daemon-inspector-credential-reenrollment")).not.toBeInTheDocument();
      expect(screen.getByTestId("daemon-inspector-reissue")).toBeEnabled();
    } else {
      expect(screen.getByTestId("daemon-inspector-credential-reenrollment")).toHaveTextContent("no usable refresh credential");
      await user.click(screen.getByRole("button", { name: "Rotate and re-enroll" }));
      await waitFor(() => { expect(m.rotate).toHaveBeenCalledWith(active.id); });
      expect(await screen.findByTestId("daemon-enrollment-token-step")).toBeInTheDocument();
    }
  });

  it("groups, collapses, searches across collapsed groups, and shows stale banner", async () => {
    const user = userEvent.setup();
    m.fleet.mockReturnValue(mkFleet({ error: "request failed", errorKind: "unavailable" }));
    render(<DaemonsPage />);

    expect(screen.getByTestId("daemon-fleet-stale")).toHaveTextContent("last known");
    expect(screen.getByTestId("daemon-group-count-active")).toHaveTextContent("1");
    await user.click(screen.getByTestId("daemon-group-toggle-active"));
    expect(screen.queryByTestId("daemon-row-active-1")).not.toBeInTheDocument();
    await user.click(screen.getByTestId("daemon-group-toggle-active"));
    expect(screen.getByTestId("daemon-row-active-1")).toBeInTheDocument();
    await user.click(screen.getByTestId("daemon-group-toggle-active"));

    await user.type(screen.getByRole("searchbox", { name: "Search daemons" }), "alpha-host");
    expect(screen.getByTestId("daemon-row-active-1")).toBeInTheDocument();
    expect(screen.queryByTestId("daemon-row-pending-1")).not.toBeInTheDocument();
  });

  it("opens inspector, uses current fleet status over stale detail, and keeps focus on the row it was opened from", async () => {
    const user = userEvent.setup();
    m.detail.mockImplementation((id: string | null) => mkDetail(id === active.id ? mkDaemon(active.id, "pending") : null));
    render(<DaemonsPage />);

    const row = screen.getByTestId("daemon-row-active-1");
    await user.click(row);
    expect(screen.getByTestId("daemon-inspector-status")).toHaveTextContent("Active");
    expect(row).toHaveFocus();
    await user.keyboard("{Escape}");
    await waitFor(() => { expect(row).toHaveAttribute("aria-pressed", "false"); });
    expect(row).toHaveFocus();
  });

  it("supports rename, reissue, unregister confirmation, and clears removed selection", async () => {
    const user = userEvent.setup();
    let daemons = [active, pending, unknown];
    m.fleet.mockImplementation(() => mkFleet({ daemons }));
    const view = render(<DaemonsPage />);

    await user.click(screen.getByTestId("daemon-row-active-1"));
    await user.click(within(screen.getByTestId("daemon-inspector-name-editor")).getByText("active-1"));
    await user.clear(screen.getByRole("textbox"));
    await user.type(screen.getByRole("textbox"), "rack-04{Enter}");
    await waitFor(() => { expect(m.rename).toHaveBeenCalledWith(active.id, { kind: "set", value: "rack-04" }); });

    await user.click(screen.getByTestId("daemon-inspector-reissue"));
    expect(await screen.findByTestId("daemon-enrollment-token-step")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Reveal" }));
    expect(screen.getByText("rotated_enrollment_token")).toBeInTheDocument();
    await user.click(screen.getByTestId("daemon-enrollment-done"));

    await user.click(screen.getByTestId("daemon-inspector-delete-button"));
    expect(screen.getByTestId("daemon-lifecycle-confirmation")).toBeInTheDocument();
    await user.click(screen.getByTestId("daemon-lifecycle-confirm-unregister"));
    await waitFor(() => { expect(m.unregister).toHaveBeenCalledWith(active.id); });

    await user.click(screen.getByTestId("daemon-row-active-1"));
    daemons = [pending, unknown];
    view.rerender(<DaemonsPage />);
    expect(screen.getByTestId("daemon-inspector-not-found")).toBeInTheDocument();
  });

  it("refetches on websocket reconnect and walks through registration flow", async () => {
    const user = userEvent.setup();
    const refetch = vi.fn();
    m.fleet.mockReturnValue(mkFleet({ refetch }));
    m.wsStatus.mockReturnValue("reconnecting");
    const view = render(<DaemonsPage />);

    m.wsStatus.mockReturnValue("connected");
    view.rerender(<DaemonsPage />);
    expect(refetch).toHaveBeenCalledTimes(1);

    await user.click(screen.getByTestId("daemon-register"));
    await user.type(screen.getByTestId("daemon-enrollment-name"), "rack-03");
    await user.click(screen.getByTestId("daemon-enrollment-create"));
    expect(await screen.findByTestId("daemon-enrollment-token-step")).toBeInTheDocument();
    expect(m.create).toHaveBeenCalledWith("rack-03");
    await waitFor(() => { expect(screen.getByText(/vtb-daemon enroll/)).toHaveTextContent("https://sacrum.example.com"); });
    await user.click(screen.getByRole("button", { name: "Reveal" }));
    expect(screen.getByText("sacrum_enrollment_token")).toBeInTheDocument();
  });
});
