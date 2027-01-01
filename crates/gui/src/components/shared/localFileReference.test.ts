import { describe, expect, it } from "vitest";
import { parseFileDestination, parseLocalFileReference } from "./localFileReference";

describe("parseLocalFileReference", () => {
  it.each([
    ["src/main.rs:8-12", 8, null],
    ["src/main.rs:L8-12", 8, null],
    ["src/main.rs#L8-L12", 8, null],
    ["src/main.rs:12:4", 12, 4],
    ["src/main.rs#L12C4", 12, 4],
    ["src/main.rs", null, null],
  ])("reads the location of %s", (value, line, column) => {
    expect(parseLocalFileReference(value, "/repo")).toEqual({ path: "src/main.rs", line, column });
  });

  it("accepts absolute paths only in the project", () => {
    expect(parseLocalFileReference("/repo/src/main.rs:12", "/repo")).not.toBeNull();
    expect(parseLocalFileReference("/other/main.rs", "/repo")).toBeNull();
    expect(parseLocalFileReference("../other/main.rs", "/repo")).toBeNull();
  });

  it.each(["file:///repo/main.rs", "vscode://file/repo/main.rs", "console.log()"])("rejects %s", (value) => {
    expect(parseLocalFileReference(value, "/repo")).toBeNull();
  });
});

describe("parseFileDestination", () => {
  const checkouts = ["/repo/feature", "/repo"];

  it("decodes a destination and finds the innermost checkout an absolute one names", () => {
    expect(parseFileDestination("/repo/feature/src/%C3%A9%20file.ts#L7C2", checkouts)).toEqual({
      root: "/repo/feature", path: "src/é file.ts", line: 7, column: 2,
    });
    expect(parseFileDestination("/repo/src/a.ts", checkouts)).toMatchObject({ root: "/repo", path: "src/a.ts" });
  });

  it.each([
    ["./src/a.ts:3", { path: "src/a.ts", line: 3 }],
    ["archive.1:12:3", { path: "archive.1", line: 12, column: 3 }],
    ["bin/run", { path: "bin/run" }],
    ["v1.2.3", { path: "v1.2.3" }],
  ])("leaves it to the checkout whether %s is a file", (destination, expected) => {
    expect(parseFileDestination(destination, checkouts)).toMatchObject({ root: null, ...expected });
  });

  it.each([
    "/foreign/a.ts", "/repo", "../a.ts", "src/../../a.ts", "%2e%2e/a.ts", "~/a.ts", "a%00.ts", "%zz",
    "file:///repo/a.ts", "javascript:alert(1)", "mailto:a@example.com", "#heading", "", ".",
  ])("rejects %s", (destination) => {
    expect(parseFileDestination(destination, checkouts)).toBeNull();
  });
});
