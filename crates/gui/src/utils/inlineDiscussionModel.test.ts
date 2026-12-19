import { describe, expect, it } from "vitest";
import { inlineDiscussionCatalog as catalog } from "../test/inlineDiscussionCatalog";
import { readInlineDiscussionPreference, resolveDiscussionModel } from "./inlineDiscussionModel";

const main = { harness: "claude" as const, providerId: "anthropic", modelId: "opus" };
const follow = { mode: "follow" as const };

describe("inline discussion choice", () => {
  it("inherits main selection, discloses defaults, and resolves dedicated catalogs without mutating main", () => {
    expect(resolveDiscussionModel(follow, catalog, main)).toMatchObject({
      providerId: "anthropic",
      modelId: "opus",
      label: "Anthropic · Opus",
      error: null,
    });
    expect(resolveDiscussionModel(follow, catalog, { harness: "claude" })).toMatchObject({
      modelId: "sonnet",
      label: "Anthropic · Sonnet (provider default)",
    });
    expect(
      resolveDiscussionModel({ mode: "dedicated", providerId: "custom", modelId: "dedicated" }, catalog, main)
    ).toMatchObject({ harness: "codex", providerId: "custom", modelId: "dedicated", error: null });
    expect(main).toEqual({ harness: "claude", providerId: "anthropic", modelId: "opus" });
  });

  it("fails closed on stale models, unknown defaults, and changed harnesses", () => {
    expect(resolveDiscussionModel(follow, catalog, { ...main, modelId: "stale" }).error).toContain("Model stale");
    const noDefaults = { ...catalog, harnesses: catalog.harnesses.map((i) => ({ ...i, default_model_id: null })) };
    expect(resolveDiscussionModel(follow, noDefaults, { ...main, modelId: null }).error).toContain("Select an explicit model");
    expect(resolveDiscussionModel(follow, catalog, { ...main, harness: "codex" }).error).toContain("configuration has changed");
  });

  it("retains inherited behavior for old installations and rejects malformed settings", () => {
    expect(readInlineDiscussionPreference(undefined)).toEqual(follow);
    for (const value of [
      null,
      {},
      "dedicated",
      { mode: "dedicated", providerId: "custom" },
      { mode: "dedicated", providerId: "custom", modelId: " " },
    ]) {
      expect(readInlineDiscussionPreference(value)).toEqual({ mode: "invalid" });
    }
  });

  it("retains effort and speed while dropping removed custom personality and blocking stale/incompatible options", () => {
    const preference = {
      mode: "dedicated" as const,
      providerId: "custom",
      modelId: "dedicated",
      reasoningEffort: "high",
      speedTier: "fast",
      personality: "friendly",
    };
    const decoded = readInlineDiscussionPreference(preference);
    const { personality: removedStyle, ...supported } = preference;
    expect(removedStyle).toBe("friendly");
    expect(decoded).toEqual(supported);

    const choice = resolveDiscussionModel(decoded, catalog, main);
    expect(choice).toMatchObject({ reasoningEffort: "high", speedTier: "fast", personality: null });
    expect(choice.label).toContain("Reasoning effort: High");
    expect(choice.label).toContain("Speed tier: Fast");
    expect(choice.label).not.toContain("Friendly");

    for (const opt of ["reasoningEffort", "speedTier"] as const) {
      expect(resolveDiscussionModel({ ...preference, [opt]: "removed" }, catalog, main).error).toContain("unavailable");
      expect(readInlineDiscussionPreference({ ...preference, [opt]: 42 }).mode).toBe("invalid");
    }

    const selection = {
      harness: "codex" as const,
      providerId: "custom",
      modelId: "dedicated",
      reasoningEffort: "high",
      speedTier: "fast",
      personality: "friendly",
    };
    expect(resolveDiscussionModel(follow, catalog, selection)).toMatchObject({
      reasoningEffort: "high",
      speedTier: "fast",
      personality: "friendly",
    });
    expect(resolveDiscussionModel(follow, catalog, { ...selection, modelId: "plain" }).error).toContain("unavailable");
  });
});
