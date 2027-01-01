import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type {
  CheckoutPolicy,
  Daemon,
  DaemonCommandError,
  ProjectCheckout,
  ProjectLocations,
  Standing,
} from "../../bindings";
import { useProjectLocations } from "../../hooks/useProjectLocations";
import { queryClient, queryKeys } from "../../query";
import { DaemonProjects } from "./DaemonProjects";

const LOCATIONS = ["studio", "attic"];
const PROJECTS = ["alpha", "beta", "gamma"];
const CONNECTION = "identity-a";

type Answer = { status: "ok"; data: unknown } | { status: "error"; error: DaemonCommandError };
type Ready = boolean | null;

/** Sacrum: what each `project@location` has, and what the owner decided. */
const sacrum = vi.hoisted(() => ({
  found: new Map<string, Ready>(),
  decided: new Map<string, boolean>(),
  offline: new Set<string>(),
  unrestricted: new Set<string>(),
  listError: null as DaemonCommandError | null,
  set: vi.fn<(...args: [string, string, string, boolean]) => Promise<Answer>>(),
}));

const minutesAgo = (minutes: number) => new Date(Date.now() - minutes * 60_000 - 1_000).toISOString();

function policyOf(decision: boolean | undefined): CheckoutPolicy {
  if (decision === undefined) return "undecided";
  return decision ? "allowed" : "denied";
}

/** The rule that `CheckoutRow::standing` is checked against Sacrum's for. */
function standingOf(project: string, location: string, policy: CheckoutPolicy): Standing {
  const ready = sacrum.found.get(`${project}@${location}`);
  if (policy === "denied") return "blocked";
  if (ready === undefined) return "no_checkout";
  if (policy === "undecided" && !sacrum.unrestricted.has(project)) return "needs_approval";
  if (sacrum.offline.has(location)) return "offline";
  if (policy === "undecided" || ready) return "available";
  return ready === null ? "awaiting_report" : "checkout_unusable";
}

function checkoutAt(project: string, location_id: string): ProjectCheckout[] {
  const pair = `${project}@${location_id}`;
  const decision = sacrum.decided.get(pair);
  if (decision === undefined && !sacrum.found.has(pair)) return [];

  const policy = policyOf(decision);
  const checked = policy === "allowed" && typeof sacrum.found.get(pair) === "boolean";
  return [{
    location_id,
    policy,
    standing: standingOf(project, location_id, policy),
    discovered_at: sacrum.found.has(pair) ? minutesAgo(2) : null,
    reported_at: checked ? minutesAgo(4) : null,
  }];
}

const list = (): Answer => {
  if (sacrum.listError) return { status: "error", error: sacrum.listError };
  const project_locations: ProjectLocations = {
    locations: LOCATIONS.map((id) => ({
      id, daemon_id: `${id}-daemon`, name: id, online: !sacrum.offline.has(id),
      last_reported_at: sacrum.offline.has(id) ? null : minutesAgo(0),
    })),
    projects: PROJECTS.map((id) => ({
      id, name: id, slug: id, locations: [], requires_approval: !sacrum.unrestricted.has(id),
      checkouts: LOCATIONS.flatMap((location) => checkoutAt(id, location)),
    })),
  };
  return { status: "ok", data: { connection_id: CONNECTION, project_locations } };
};

const accept = (_: string, project: string, location: string, enabled: boolean): Promise<Answer> => {
  sacrum.decided.set(`${project}@${location}`, enabled);
  return Promise.resolve({ status: "ok", data: { connection_id: CONNECTION } });
};

vi.mock("../../bindings", () => ({
  commands: {
    getSacrumConnectionIdentity: () => Promise.resolve({ status: "ok", data: "identity-a" }),
    listProjectLocations: () => Promise.resolve(list()),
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

const at = (location: string) => within(screen.getByTestId(`${location}-daemon`));
const row = (project: string, location: string) => within(at(location).getByTestId(`daemon-project-${project}`));
const button = (action: string, project: string, location: string) =>
  screen.findByRole("button", { name: `${action} ${project} at ${location}` });
const refresh = () => queryClient.invalidateQueries({ queryKey: queryKeys.daemons.projectLocations(CONNECTION) });

/** The rows of a location, in order, with their state and action. */
const shown = (location: string) =>
  at(location).queryAllByTestId(/^daemon-project-/).map((each) =>
    `${within(each).getByRole("status").textContent} | ${within(each).getByRole("button").getAttribute("aria-label") ?? ""}`
  );

const happen = {
  find: (pair: string) => { sacrum.found.set(pair, true); },
  lose: (pair: string) => { sacrum.found.delete(pair); },
  disconnect: (_: string, location: string) => { sacrum.offline.add(location); },
  reconnect: (_: string, location: string) => { sacrum.offline.delete(location); },
};

function expectRowsOf(location: string) {
  const expected = PROJECTS.flatMap((id) => checkoutAt(id, location).map((checkout) => ({ id, ...checkout })));
  const isBlocked = ({ policy }: ProjectCheckout) => policy === "denied";
  const order = [...expected.filter((each) => !isBlocked(each)), ...expected.filter(isBlocked)];
  const rows = at(location).queryAllByTestId(/^daemon-project-/).map(({ dataset }) => dataset.testid);
  expect(rows).toEqual(order.map(({ id }) => `daemon-project-${id}`));

  for (const { id, policy, standing } of expected) {
    const available = row(id, location).queryByText("Available") !== null;
    expect(available).toBe(standing === "available");
    if (policy !== "allowed" && !sacrum.unrestricted.has(id)) expect(available).toBe(false);
  }
}

function reset() {
  cleanup();
  queryClient.clear();
  sacrum.listError = null;
  sacrum.set.mockReset().mockImplementation(accept);
  sacrum.decided = new Map();
  sacrum.found = new Map();
  sacrum.offline = new Set();
  sacrum.unrestricted = new Set();
}

describe("DaemonProjects", () => {
  beforeEach(reset);

  it("shows a project shared by two machines, and several projects on one", async () => {
    sacrum.found = new Map<string, Ready>([["alpha@studio", true], ["alpha@attic", true], ["beta@studio", false], ["gamma@studio", null]]);
    sacrum.decided = new Map([["alpha@studio", true], ["alpha@attic", true], ["beta@studio", true], ["gamma@studio", true]]);
    sacrum.offline.add("attic");
    show();
    await button("Block", "alpha", "studio");

    expect(shown("studio")).toEqual([
      "Available | Block alpha at studio",
      "Checkout unusable | Block beta at studio",
      "Waiting for report | Block gamma at studio",
    ]);
    expect(shown("attic")).toEqual(["Offline | Block alpha at attic"]);
    expect(row("alpha", "studio").getByText("Checkout found 2m ago. Checked 4m ago. Also at attic (offline).")).toBeInTheDocument();
    expect(at("studio").getByText("Last report, including free resources, just now.")).toBeInTheDocument();
    expect(at("attic").getByText("Not connected, so nothing starts here.")).toBeInTheDocument();
  });

  it.each([
    ["the page opens again", () => { cleanup(); show(); }],
    ["the window is shown again", () => { fireEvent(window, new Event("visibilitychange")); }],
  ])("reads the current state as soon as %s", async (_, comeBack) => {
    sacrum.found = new Map<string, Ready>([["alpha@studio", true]]);
    sacrum.decided = new Map([["alpha@studio", true]]);
    sacrum.offline.add("studio");
    show();
    await button("Block", "alpha", "studio");
    expect(shown("studio")).toEqual(["Offline | Block alpha at studio"]);

    sacrum.offline.delete("studio");
    comeBack();

    await waitFor(() => { expect(shown("studio")).toEqual(["Available | Block alpha at studio"]); });
  });

  it("asks before a found project runs where the project is restricted, and not where it is not", async () => {
    sacrum.found = new Map<string, Ready>([["alpha@studio", null], ["beta@studio", null]]);
    sacrum.unrestricted.add("beta");
    show([daemon("studio")]);
    await button("Allow", "alpha", "studio");

    expect(shown("studio")).toEqual(["Needs your OK | Allow alpha at studio", "Available | Allow beta at studio"]);
    expect(sacrum.set).not.toHaveBeenCalled();
  });

  it("keeps blocked projects apart, and the keyboard on the project that was changed", async () => {
    const user = userEvent.setup();
    sacrum.found = new Map<string, Ready>([["alpha@studio", true], ["beta@studio", true]]);
    sacrum.decided = new Map([["alpha@studio", true], ["beta@studio", true]]);
    show([daemon("studio")]);
    (await button("Block", "alpha", "studio")).focus();

    await user.keyboard("{Enter}");
    const allow = await button("Allow", "alpha", "studio");

    expect(allow).toHaveFocus();
    expect(shown("studio")).toEqual(["Available | Block beta at studio", "Blocked | Allow alpha at studio"]);
    const heading = screen.getByRole("heading", { name: "Blocked by you" });
    expect(heading.compareDocumentPosition(allow)).toBe(Node.DOCUMENT_POSITION_FOLLOWING);
  });

  it("explains a missing checkout without offering to clone it", async () => {
    const user = userEvent.setup();
    sacrum.decided.set("alpha@studio", true);
    show([daemon("studio")]);
    expect(await screen.findByText(/found no checkout\. Vertebrae does not clone repositories\./)).toBeInTheDocument();

    const absent = screen.getByRole("button", { name: /No checkout reported/ });
    expect(absent).toHaveAttribute("aria-expanded", "false");
    expect(shown("studio")).toHaveLength(1);

    await user.click(absent);
    expect(shown("studio").slice(1)).toEqual([" | Allow beta at studio", " | Allow gamma at studio"]);
    expect(screen.queryByRole("button", { name: /clone/i })).not.toBeInTheDocument();
  });

  it("only changes what the owner pressed, through discovery, lost checkouts and reconnects", async () => {
    await hegel.testAsync(async (tc) => {
      reset();
      sacrum.unrestricted = new Set(PROJECTS.filter(() => tc.draw(gs.booleans())));
      show();
      await waitFor(() => { expect(screen.getAllByRole("button", { name: /No checkout reported/ })).toHaveLength(2); });
      const pressed: [string, string, boolean][] = [];

      const press = async (project: string, location: string) => {
        const control = at(location).queryByRole("button", { name: new RegExp(`^(Allow|Block) ${project} at`) });
        if (!control) return;
        pressed.push([project, location, control.textContent === "Allow"]);
        fireEvent.click(control);
        await waitFor(() => { expect(sacrum.set).toHaveBeenCalledTimes(pressed.length); });
      };

      const steps = tc.draw(gs.integers({ minValue: 1, maxValue: 8 }));
      for (let step = 0; step < steps; step += 1) {
        const project = tc.draw(gs.sampledFrom(PROJECTS));
        const location = tc.draw(gs.sampledFrom(LOCATIONS));
        const event = tc.draw(gs.sampledFrom(["find", "lose", "disconnect", "reconnect", "press", "press"] as const));

        if (event === "press") await press(project, location);
        else happen[event](`${project}@${location}`, location);
        await act(refresh);
        await waitFor(() => { expect(screen.queryByText(/Allowing…|Blocking…/)).toBeNull(); });

        expect(sacrum.set.mock.calls.map(([, ...change]) => change)).toEqual(pressed);
        LOCATIONS.forEach(expectRowsOf);
      }
    }, { testCases: 25 });
  }, 60_000);

  it.each([
    ["unknown_refusal", "Project or location unavailable", "Not changed. Project or location unavailable"],
    ["ambiguous_transport", "connection reset", "Sacrum did not confirm this change."],
  ] as const)("shows a %s error on its own row until the next try", async (kind, message, text) => {
    const user = userEvent.setup();
    sacrum.found = new Map<string, Ready>([["gamma@studio", true], ["alpha@studio", true]]);
    sacrum.set.mockResolvedValueOnce({ status: "error", error: { code: kind, message } });
    show([daemon("studio")]);
    await user.click(await button("Allow", "gamma", "studio"));

    expect(await screen.findByRole("alert")).toHaveTextContent(text);
    expect(row("gamma", "studio").getByRole("alert")).toBeInTheDocument();
    expect(row("gamma", "studio").getByText("Needs your OK")).toBeInTheDocument();

    await user.click(await button("Allow", "gamma", "studio"));
    await waitFor(() => { expect(row("gamma", "studio").getByText("Available")).toBeInTheDocument(); });
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  });

  it("shows progress, not success, and ignores more clicks until the change is confirmed", async () => {
    const user = userEvent.setup();
    let confirm = () => {};
    sacrum.found.set("gamma@studio", true);
    sacrum.set.mockImplementationOnce((...args) =>
      new Promise((resolve) => { confirm = () => { resolve(accept(...args)); }; })
    );
    show([daemon("studio")]);
    const control = await button("Allow", "gamma", "studio");
    await user.click(control);
    expect(await screen.findByText("Allowing…")).toBeInTheDocument();
    expect(control).toHaveFocus();

    await user.click(control);
    expect(sacrum.set).toHaveBeenCalledTimes(1);
    confirm();
    await waitFor(() => { expect(row("gamma", "studio").getByRole("status")).toHaveTextContent("Available"); });
    expect(control).toHaveFocus();
  });

  it("keeps the last known state when it cannot be read again", async () => {
    sacrum.found.set("alpha@studio", true);
    sacrum.decided.set("alpha@studio", true);
    show([daemon("studio")]);
    await button("Block", "alpha", "studio");
    sacrum.listError = { code: "unavailable", message: "backend unavailable" };
    await refresh();

    expect(await screen.findByRole("alert")).toHaveTextContent("Sacrum could not be reached. Showing the last known state.");
    expect(row("alpha", "studio").getByText("Available")).toBeInTheDocument();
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
    expect(screen.queryByRole("button")).not.toBeInTheDocument();
  });
});
