import { describe, expect, it } from "vitest";
import { harnessDisplayName, isHarnessSelectable, isSessionHarnessLocked, lifecycleLabel } from "./chatHelpers";
import type { LocalChatHarnessInfo } from "../../bindings";

const harness = (id: "claude" | "codex", available: boolean): LocalChatHarnessInfo => ({
  harness: id, label: id === "claude" ? "Claude" : "Codex", available, unavailable_reason: available ? null : "Not installed",
  default_model_id: available ? "sonnet" : null, default_reasoning_effort: null, reasoning_efforts: [], supports_resume: true, models: [],
});

describe("chatHelpers", () => {
  it("formats harness names and lifecycle labels", () => {
    expect([harnessDisplayName("claude"), harnessDisplayName("codex")]).toEqual(["Claude", "Codex"]);
    const pairs = [["starting", "Starting"], ["resuming", "Resuming"], ["sending", "Sending"], ["streaming", "Streaming"], ["closing", "Closing"], ["closed", "Closed"], ["error", "Failed"], ["idle", "Ready"]] as const;
    for (const [k, v] of pairs) expect(lifecycleLabel(k)).toBe(v);
  });

  it("computes harness lock and selectability", () => {
    expect(isSessionHarnessLocked({ backendSessionId: null, providerResumeId: null })).toBe(false);
    expect(isSessionHarnessLocked({ backendSessionId: "b", providerResumeId: null })).toBe(true);
    expect(isSessionHarnessLocked({ backendSessionId: null, providerResumeId: "r" })).toBe(true);

    const claude = harness("claude", true), codex = harness("codex", false);
    expect(isHarnessSelectable(claude, "claude", false)).toBe(true);
    expect(isHarnessSelectable(claude, "codex", false)).toBe(true);
    expect(isHarnessSelectable(codex, "codex", false)).toBe(false);
    expect(isHarnessSelectable(claude, "claude", true)).toBe(true);
    expect(isHarnessSelectable(codex, "claude", true)).toBe(false);
    expect(isHarnessSelectable(codex, "codex", true)).toBe(true);
  });
});
