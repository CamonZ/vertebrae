import { describe, expect, it } from "vitest";
import { getDescendantTaskIds } from "./getDescendantTaskIds";
import { createMockTask } from "../test/test-utils";

const t = (id: string, parent_id: string | null = null) => createMockTask({ id, parent_id });

describe("getDescendantTaskIds", () => {
  it("handles leaf, multi-level descendants, missing root, siblings, and cycles", () => {
    expect(getDescendantTaskIds("root", [t("root")])).toEqual(["root"]);
    expect(getDescendantTaskIds("missing", [t("x")])).toEqual([]);
    expect(new Set(getDescendantTaskIds("r", [t("r"), t("s"), t("c", "r")]))).toEqual(new Set(["r", "c"]));

    const tree = [t("epic"), t("ticket-1", "epic"), t("ticket-2", "epic"), t("task-1", "ticket-1"), t("task-2", "ticket-1"), t("unrelated")];
    const ids = getDescendantTaskIds("epic", tree);
    expect(new Set(ids)).toEqual(new Set(["epic", "ticket-1", "ticket-2", "task-1", "task-2"]));
    expect(ids).toHaveLength(5);

    expect(new Set(getDescendantTaskIds("a", [t("a", "b"), t("b", "a"), t("c", "a")]))).toEqual(new Set(["a", "b", "c"]));
  });
});
