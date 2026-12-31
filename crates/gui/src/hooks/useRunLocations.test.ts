import { act, renderHook, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { commands, type Daemon } from "../bindings";
import { queryClient } from "../query";
import { createMockTaskRun } from "../test/test-utils";
import { locationChoices, runLocation, useRunLocations } from "./useRunLocations";

const daemon = (id: string, display_name: string): Daemon => ({
  id, display_name, name: display_name, status: "active", max_concurrency: null, enrolled_at: null,
  removed_at: null, inserted_at: "2026-09-05T10:00:00Z", updated_at: "2026-09-05T10:00:00Z",
});
const fleet = (connection_id: string, daemons: Daemon[]) =>
  ({ status: "ok" as const, data: { connection_id, daemons } });

const placed = createMockTaskRun({ actual_location_id: "location-1234", actual_daemon_id: "daemon-a" });

describe("run locations", () => {
  beforeEach(() => {
    vi.restoreAllMocks();
    queryClient.clear();
  });

  it("names the recorded owner and never guesses one", () => {
    const daemons = [daemon("daemon-a", "Studio Mac")];

    expect(runLocation(placed, daemons)).toEqual({ id: "location-1234", label: "Studio Mac" });
    expect(runLocation(placed, [])).toEqual({ id: "location-1234", label: "Location location" });
    expect(runLocation({ actual_daemon_id: "daemon-a" }, daemons)).toEqual({ id: "daemon-a", label: "Studio Mac" });
    expect(runLocation({}, daemons)).toBeNull();
  });

  it("offers each location once and tells equal names apart", () => {
    const build = { id: "aaaaaaaa-1", label: "Build" };
    const twin = { id: "bbbbbbbb-2", label: "Build" };
    const studio = { id: "cccccccc-3", label: "Studio" };

    expect(locationChoices([studio, twin, build, studio])).toEqual([
      { id: build.id, label: "Build (aaaaaaaa)" },
      { id: twin.id, label: "Build (bbbbbbbb)" },
      studio,
    ]);
  });

  it("does not name runs from another account's fleet", async () => {
    const list = vi.spyOn(commands, "listDaemonFleet")
      .mockResolvedValue(fleet("account-b", [daemon("daemon-a", "Someone else's Mac")]));
    const { result } = renderHook(() => useRunLocations("account-a"));

    await waitFor(() => { expect(list).toHaveBeenCalledWith("account-a"); });
    await act(() => Promise.resolve());

    expect(result.current(placed)?.label).toBe("Location location");
  });
});
