import { QueryClientProvider } from "@tanstack/react-query";
import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type {
  Availability,
  Daemon,
  DaemonCommandError,
  ProjectLocations,
  ProjectRevisions,
  ReportedRevision,
  TargetObservation,
} from "../../bindings";
import { useProjectLocations } from "../../hooks/useProjectLocations";
import { queryClient, queryKeys } from "../../query";
import { DaemonProjects } from "./DaemonProjects";

const LOCATIONS = ["studio", "attic"];
const PROJECTS = ["alpha", "beta", "gamma"];
const CONNECTION = "identity-a";

type Answer = { status: "ok"; data: unknown } | { status: "error"; error: DaemonCommandError };

/** Sacrum: the state of every enabled `project@location`. */
const sacrum = vi.hoisted(() => ({
  enabled: new Map<string, string>(),
  reported: new Map<string, ReportedRevision>(),
  compare: vi.fn<(projects: ProjectRevisions[]) => Promise<Answer>>(),
  listError: null as DaemonCommandError | null,
  set: vi.fn<(...args: [string, string, string, boolean]) => Promise<Answer>>(),
}));

const list = (): Answer => {
  if (sacrum.listError) return { status: "error", error: sacrum.listError };
  const project_locations: ProjectLocations = {
    locations: LOCATIONS.map((id) => ({ id, daemon_id: `${id}-daemon`, name: id })),
    projects: PROJECTS.map((id) => ({
      id,
      name: id,
      slug: id,
      locations: LOCATIONS.flatMap((location_id) => {
        const state = sacrum.enabled.get(`${id}@${location_id}`);
        const reported = sacrum.reported.get(`${id}@${location_id}`) ?? null;
        return state ? [{ location_id, state: state as Availability, reported }] : [];
      }),
    })),
  };
  return { status: "ok", data: { connection_id: CONNECTION, project_locations } };
};

const accept = (_: string, project: string, location: string, enabled: boolean): Promise<Answer> => {
  const pair = `${project}@${location}`;
  if (enabled) sacrum.enabled.set(pair, "provisioning");
  else sacrum.enabled.delete(pair);
  return Promise.resolve({ status: "ok", data: { connection_id: CONNECTION } });
};

vi.mock("../../bindings", () => ({
  commands: {
    getSacrumConnectionIdentity: () => Promise.resolve({ status: "ok", data: "identity-a" }),
    listProjectLocations: () => Promise.resolve(list()),
    compareRevisions: (projects: ProjectRevisions[]) => sacrum.compare(projects),
    setProjectLocation: (...args: [string, string, string, boolean]) => sacrum.set(...args),
  },
}));

const daemon = (location: string) => ({ id: `${location}-daemon`, status: "active" }) as Daemon;

function Both({ daemons }: { daemons: Daemon[] }) {
  const read = useProjectLocations();
  return daemons.map((each) => (
    <div key={each.id} data-testid={each.id}>
      <DaemonProjects daemon={each} read={read} />
    </div>
  ));
}

function show(daemons = LOCATIONS.map(daemon)) {
  render(
    <QueryClientProvider client={queryClient}>
      <Both daemons={daemons} />
    </QueryClientProvider>
  );
}

const row = (project: string, location: string) =>
  within(within(screen.getByTestId(`${location}-daemon`)).getByTestId(`daemon-project-${project}`));
const toggle = (project: string, location: string) =>
  screen.findByRole("switch", { name: `${project} at ${location}` });

/** What each of the six rows shows: its switch and its state. */
const shown = () =>
  Object.fromEntries(
    PROJECTS.flatMap((project) =>
      LOCATIONS.map((location) => {
        const checked = row(project, location).getByRole("switch").getAttribute("aria-checked");
        return [`${project}@${location}`, `${checked ?? ""} ${row(project, location).getByRole("status").textContent}`];
      })
    )
  );

describe("DaemonProjects", () => {
  beforeEach(() => {
    queryClient.clear();
    sacrum.listError = null;
    sacrum.reported.clear();
    sacrum.compare.mockReset();
    sacrum.set.mockReset().mockImplementation(accept);
    sacrum.enabled = new Map([
      ["alpha@studio", "ready"],
      ["alpha@attic", "offline"],
      ["beta@studio", "failed"],
      ["beta@attic", "requested"],
    ]);
  });

  it("changes only the pair whose switch was used", async () => {
    const user = userEvent.setup();
    show();
    await toggle("alpha", "studio");
    const expected: Record<string, string> = {
      "alpha@studio": "true Ready",
      "alpha@attic": "true Offline",
      "beta@studio": "true Failed",
      "beta@attic": "true Requested",
      "gamma@studio": "false ",
      "gamma@attic": "false ",
    };
    expect(shown()).toEqual(expected);
    expect(row("alpha", "studio").getByText("Also at attic.")).toBeInTheDocument();

    await user.click(await toggle("gamma", "attic"));
    expected["gamma@attic"] = "true Provisioning";
    await waitFor(() => { expect(shown()).toEqual(expected); });

    await user.click(await toggle("alpha", "studio"));
    expected["alpha@studio"] = "false ";
    await waitFor(() => { expect(shown()).toEqual(expected); });
    expect(sacrum.set.mock.calls).toEqual([
      [CONNECTION, "gamma", "attic", true],
      [CONNECTION, "alpha", "studio", false],
    ]);
  });

  it.each([
    ["unknown_refusal", "Project or location unavailable", "Not changed. Project or location unavailable"],
    ["ambiguous_transport", "connection reset", "Sacrum did not confirm this change."],
  ] as const)("shows a %s error on its own row until the next try", async (kind, message, text) => {
    const user = userEvent.setup();
    sacrum.set.mockResolvedValueOnce({ status: "error", error: { code: kind, message } });
    show();
    await user.click(await toggle("gamma", "studio"));

    expect(await screen.findByRole("alert")).toHaveTextContent(text);
    expect(row("gamma", "studio").getByRole("alert")).toBeInTheDocument();
    expect(await toggle("gamma", "studio")).not.toBeChecked();

    await user.click(await toggle("gamma", "studio"));
    await waitFor(() => { expect(row("gamma", "studio").getByText("Provisioning")).toBeInTheDocument(); });
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  });

  it("shows progress, not success, and ignores more clicks until the change is confirmed", async () => {
    const user = userEvent.setup();
    let confirm = () => {};
    sacrum.set.mockImplementationOnce((...args) =>
      new Promise((resolve) => { confirm = () => { resolve(accept(...args)); }; })
    );
    show();
    const control = await toggle("gamma", "studio");
    await user.click(control);
    expect(await screen.findByText("Enabling…")).toBeInTheDocument();
    expect(control).not.toBeChecked();
    expect(control).toHaveFocus();

    await user.click(control);
    expect(sacrum.set).toHaveBeenCalledTimes(1);
    confirm();
    await waitFor(() => { expect(control).toBeChecked(); });
    expect(control).toHaveFocus();
  });

  it("keeps the last known state when it cannot be read again", async () => {
    show([daemon("studio")]);
    await toggle("alpha", "studio");
    sacrum.listError = { code: "unavailable", message: "backend unavailable" };
    await queryClient.invalidateQueries({ queryKey: queryKeys.daemons.projectLocations(CONNECTION) });

    expect(await screen.findByRole("alert")).toHaveTextContent("Sacrum could not be reached. Showing the last known state.");
    expect(row("alpha", "studio").getByText("Ready")).toBeInTheDocument();
  });

  it("shows how current each reported commit is, whatever the location's state", async () => {
    const [behind, equal, target] = ["a", "b", "c"].map((digit) => digit.repeat(40)) as [string, string, string];
    const minutesAgo = (minutes: number) => new Date(Date.now() - minutes * 60_000).toISOString();
    sacrum.enabled.set("beta@studio", "provisioning");
    sacrum.reported = new Map([
      ["alpha@studio", { revision: behind, at: minutesAgo(2) }],
      ["alpha@attic", { revision: equal, at: minutesAgo(30) }],
      ["beta@studio", { revision: equal, at: minutesAgo(7) }],
    ]);
    const fetched: TargetObservation = {
      state: "fetched", branch: "main", revision: target, fetched_at: minutesAgo(1),
      compared: [
        { revision: behind, relation: { kind: "behind", behind: 3 } },
        { revision: equal, relation: { kind: "equal" } },
      ],
    };
    sacrum.compare.mockImplementation((projects) => Promise.resolve({
      status: "ok",
      data: projects.map(({ project_id }) => ({
        project_id,
        target: project_id === "alpha" ? fetched : { state: "unknown", reason: "no_checkout" },
      })),
    }));
    show();

    expect(await screen.findByText("3 commits behind main")).toBeInTheDocument();
    expect(row("alpha", "studio").getByRole("status")).toHaveTextContent("Ready");
    expect(row("alpha", "studio").getByText("aaaaaaaaaa").parentElement).toHaveTextContent("aaaaaaaaaa reported 2m ago");
    expect(row("alpha", "studio").getByText("cccccccccc").parentElement).toHaveTextContent("cccccccccc on main, fetched 1m ago");

    expect(row("alpha", "attic").getByText("Last known commit: Up to date with main")).toBeInTheDocument();
    expect(row("alpha", "attic").getByRole("status")).toHaveTextContent("Offline");
    expect(row("beta", "studio").getByText(/this machine has no checkout/)).toBeInTheDocument();
    expect(row("beta", "studio").getByRole("status")).toHaveTextContent("Provisioning");
    expect(row("gamma", "studio").queryByText(/Freshness|Comparing/)).not.toBeInTheDocument();
  });

  it("does not keep a comparison that can no longer be read", async () => {
    sacrum.reported.set("alpha@studio", { revision: "a".repeat(40), at: new Date().toISOString() });
    sacrum.compare.mockResolvedValue({ status: "error", error: { code: "unavailable", message: "gone" } });
    show([daemon("studio")]);

    expect(await screen.findByText(/the daemon on this machine did not answer/)).toBeInTheDocument();
    expect(row("alpha", "studio").getByText("Ready")).toBeInTheDocument();
  });

  it("explains a Sacrum without project locations", async () => {
    sacrum.listError = { code: "locations_unsupported", message: "unsupported" };
    show([daemon("studio")]);
    expect(await screen.findByText(/does not support project locations yet/)).toBeInTheDocument();
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  });

  it("explains a daemon without a location", async () => {
    show([daemon("unbound")]);
    expect(await screen.findByText(/no location yet/)).toBeInTheDocument();
    expect(screen.queryByRole("switch")).not.toBeInTheDocument();
  });
});
