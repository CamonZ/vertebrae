import { QueryClientProvider } from "@tanstack/react-query";
import { render, screen, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { Daemon, ProjectLocations, ProjectRevisions, Standing, TargetObservation } from "../../bindings";
import { queryClient } from "../../query";
import { DaemonProjects } from "./DaemonProjects";

const compare = vi.hoisted(() => vi.fn<(projects: ProjectRevisions[]) => Promise<unknown>>());

vi.mock("../../bindings", () => ({
  commands: { compareRevisions: (projects: ProjectRevisions[]) => compare(projects) },
}));

const [BEHIND, EQUAL, TARGET] = ["a", "b", "c"].map((digit) => digit.repeat(40)) as [string, string, string];
const minutesAgo = (minutes: number) => new Date(Date.now() - minutes * 60_000 - 1_000).toISOString();

const project = (id: string, standing: Standing, revision: string | null): ProjectLocations["projects"][number] => ({
  id, name: id, slug: id, requires_approval: true,
  locations: [{ location_id: "here", state: "ready", reported: revision ? { revision, at: minutesAgo(2) } : null }],
  checkouts: [{ location_id: "here", standing, policy: "allowed", discovered_at: minutesAgo(1), reported_at: minutesAgo(2) }],
});

function show(online: boolean, projects: ProjectLocations["projects"]) {
  const data: ProjectLocations = {
    locations: [{ id: "here", daemon_id: "studio", name: "studio", online, last_reported_at: null }],
    projects,
  };
  render(
    <QueryClientProvider client={queryClient}>
      <DaemonProjects
        daemon={{ id: "studio" } as Daemon}
        read={{ data, isLoading: false, isRefreshing: false, error: null, errorKind: null, connectionId: "identity-a", readAt: null, refetch: vi.fn() }}
      />
    </QueryClientProvider>
  );
}

const row = (id: string) => within(screen.getByTestId(`daemon-project-${id}`));

describe("revision freshness in DaemonProjects", () => {
  beforeEach(() => {
    queryClient.clear();
    const fetched: TargetObservation = {
      state: "fetched", branch: "main", revision: TARGET, fetched_at: minutesAgo(1),
      compared: [
        { revision: BEHIND, relation: { kind: "behind", behind: 3 } },
        { revision: EQUAL, relation: { kind: "equal" } },
      ],
    };
    compare.mockReset().mockImplementation((projects) => Promise.resolve({
      status: "ok",
      data: projects.map(({ project_id }) => ({
        project_id,
        target: project_id === "beta" ? { state: "unknown", reason: "no_checkout" } : fetched,
      })),
    }));
  });

  it("shows how current each reported commit is, apart from the standing", async () => {
    show(true, [
      project("alpha", "available", BEHIND),
      project("beta", "awaiting_report", EQUAL),
      project("gamma", "available", null),
    ]);

    expect(await screen.findByText("3 commits behind main")).toBeInTheDocument();
    expect(row("alpha").getByRole("status")).toHaveTextContent("Available");
    expect(row("alpha").getByText("aaaaaaaaaa").parentElement).toHaveTextContent("aaaaaaaaaa reported 2m ago");
    expect(row("alpha").getByText("cccccccccc").parentElement).toHaveTextContent("cccccccccc on main, fetched 1m ago");

    expect(row("beta").getByText(/this machine has no checkout/)).toBeInTheDocument();
    expect(row("beta").getByRole("status")).toHaveTextContent("Waiting for report");
    expect(row("gamma").queryByText(/Freshness|Comparing/)).not.toBeInTheDocument();
  });

  it("gives the age of a check once", () => {
    show(true, [project("alpha", "available", EQUAL), project("gamma", "available", null)]);

    expect(row("alpha").getByText("Checkout found 1m ago.")).toBeInTheDocument();
    expect(row("gamma").getByText("Checkout found 1m ago. Checked 2m ago.")).toBeInTheDocument();
  });

  it("calls the commit of an offline location its last known one", async () => {
    show(false, [project("alpha", "offline", EQUAL)]);

    expect(await screen.findByText("Last known commit: Up to date with main")).toBeInTheDocument();
    expect(row("alpha").getByRole("status")).toHaveTextContent("Offline");
  });

  it("does not keep a comparison that can no longer be read", async () => {
    compare.mockResolvedValue({ status: "error", error: { code: "unavailable", message: "gone" } });
    show(true, [project("alpha", "available", BEHIND)]);

    expect(await screen.findByText(/the daemon on this machine did not answer/)).toBeInTheDocument();
    expect(row("alpha").getByText("Available")).toBeInTheDocument();
  });
});
