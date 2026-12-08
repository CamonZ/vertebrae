import { describe, expect, it } from "vitest";
import { parsePermissionMode } from "./permissionMode";

describe("parsePermissionMode", () => {
  it("accepts the core camelCase permission modes", () => {
    expect(parsePermissionMode("acceptEdits")).toBe("acceptEdits");
    expect(parsePermissionMode("plan")).toBe("plan");
  });

  it("maps legacy snake_case persisted values", () => {
    expect(parsePermissionMode("accept_edits")).toBe("acceptEdits");
    expect(parsePermissionMode("bypass_permissions")).toBe("bypassPermissions");
    expect(parsePermissionMode("dont_ask")).toBe("dontAsk");
  });

  it("rejects unknown values", () => {
    expect(parsePermissionMode("yolo")).toBeUndefined();
    expect(parsePermissionMode(null)).toBeUndefined();
  });
});
