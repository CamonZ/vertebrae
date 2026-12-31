import { cleanup, render, screen } from "@testing-library/react";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { afterEach, expect, it, vi } from "vitest";
import type { Daemon, JsonValue } from "../bindings";
import { DaemonInspector } from "../components/Daemons/DaemonInspector";
import { DaemonFleetList } from "../pages/daemons/DaemonFleetList";
import { formatDaemonCapabilityReadiness } from "./filters";

type Entry = boolean | null | "unknown";
type Group = Record<string, Entry>;
type Report = Record<string, JsonValue>;

const ENTRIES: Entry[] = [true, false, null, "unknown"];
const NAMES = {
  tools: ["git", "docker", "xcode"],
  providers: ["anthropic", "openai"],
  harnesses: ["claude_code", "codex"],
};

/**
 * The capability rule of `Sacrum.DaemonHealth.fresh_status/1`. A location that
 * is not healthy is refused as `location_degraded` by `LocationAdmission`.
 */
function isHealthyInSacrum(report: Report | null): boolean {
  let entries = 0;

  for (const group of Object.values(report ?? {})) {
    if (typeof group !== "object") continue;
    for (const entry of Object.values(group ?? {})) {
      if (entry !== true) return false;
      entries += 1;
    }
  }

  return entries > 0;
}

function isFullyReady(text: string): boolean {
  const count = /^(\d+)\/(\d+) ready$/.exec(text);
  return count !== null && count[1] === count[2];
}

function drawReport(tc: hegel.TestCase): Report | null {
  if (tc.draw(gs.integers({ minValue: 0, maxValue: 9 })) === 0) return null;

  const report: Report = {};
  if (tc.draw(gs.booleans())) report.draining = tc.draw(gs.booleans());
  for (const [group, names] of Object.entries(NAMES)) {
    if (!tc.draw(gs.booleans())) continue;
    const entries: Group = {};
    for (const name of names) {
      const entry = tc.draw(
        gs.sampledFrom([undefined, true, true, ...ENTRIES])
      );
      if (entry !== undefined) entries[name] = entry;
    }
    report[group] = entries;
  }
  return report;
}

function shownReadiness(capabilities: Report | null) {
  const daemon: Daemon = {
    id: "daemon-1",
    status: "active",
    name: "rack-03",
    display_name: "rack-03",
    max_concurrency: null,
    enrolled_at: null,
    removed_at: null,
    inserted_at: null,
    updated_at: null,
    capabilities,
  };
  render(
    <>
      <DaemonFleetList
        isLoading={false}
        error={null}
        errorKind={null}
        totalCount={1}
        filteredDaemons={[daemon]}
        groups={[{ status: "active", daemons: [daemon] }]}
        projectLocations={null}
        selectedDaemonId={null}
        isGroupCollapsed={() => false}
        onToggleGroup={vi.fn()}
        onSelectDaemon={vi.fn()}
        onRefetch={vi.fn()}
      />
      <DaemonInspector
        daemon={daemon}
        isLoading={false}
        error={null}
        onClose={vi.fn()}
        onReissue={vi.fn()}
        onUnregister={vi.fn()}
        onExitAnimationEnd={vi.fn()}
      />
    </>
  );

  const row = screen.getByTestId("daemon-row-daemon-1");
  const label = screen.getByText("Capability readiness", { selector: "dt" });
  const shown = {
    fleet: row.querySelector(".daemon-col-wide")?.textContent ?? "",
    inspector: label.nextElementSibling?.textContent ?? "",
  };
  cleanup();
  return shown;
}

afterEach(cleanup);

it("shows a daemon as fully ready in both surfaces only when Sacrum finds it healthy", () => {
  hegel.test(
    (tc) => {
      const report = drawReport(tc);
      const healthy = isHealthyInSacrum(report);
      const { fleet, inspector } = shownReadiness(report);

      expect(isFullyReady(fleet)).toBe(healthy);
      expect(isFullyReady(inspector)).toBe(healthy);
      expect(fleet).toBe(inspector === "Unknown" ? "—" : inspector);
    },
    { testCases: 200 }
  );
});

/** Every mix of absent, ready, unavailable and unknown for two names per group. */
it("agrees with Sacrum on every small report", () => {
  const pairs = ENTRIES.flatMap((first) =>
    ENTRIES.map((second) => ({ first, second }))
  );
  const groups: Group[] = [
    {},
    ...ENTRIES.map((first) => ({ first })),
    ...pairs,
  ];
  const withGroup = (reports: Report[], name: string) =>
    reports.flatMap((report) => [
      report,
      ...groups.map((group) => ({ ...report, [name]: group })),
    ]);
  const reports = Object.keys(NAMES).reduce(withGroup, [{}]);

  const disagreements = reports.filter(
    (report) =>
      isFullyReady(formatDaemonCapabilityReadiness(report)) !==
      isHealthyInSacrum(report)
  );

  expect(reports).toHaveLength(22 ** 3);
  expect(disagreements).toEqual([]);
});

it.each<[string, Report, string]>([
  [
    "Git is missing",
    { tools: { git: false }, providers: { openai: true } },
    "1/2 ready (1 unavailable)",
  ],
  [
    "Git is unknown",
    { tools: { git: null }, providers: { openai: true } },
    "1/2 ready (1 unknown)",
  ],
  [
    "only Git is reported, as missing",
    { tools: { git: false } },
    "0/1 ready (1 unavailable)",
  ],
  [
    "entries fall short in both ways",
    { tools: { git: false, xcode: null }, providers: { openai: true } },
    "1/3 ready (1 unavailable, 1 unknown)",
  ],
  ["nothing is known", { tools: { git: null } }, "Unknown"],
])("explains the shortfall when %s", (_case, report, expected) => {
  expect(formatDaemonCapabilityReadiness(report)).toBe(expected);
});
