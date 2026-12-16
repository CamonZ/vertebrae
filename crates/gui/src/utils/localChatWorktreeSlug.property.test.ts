import { expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { localChatWorktreeSlug } from "./localChatSessionGroups";

const segment = gs.sampledFrom([
  "work",
  "vertebrae",
  "vertebrae-edb62f6f",
  "a b",
  "x.y",
]);

const drawSegments = (tc: hegel.TestCase) =>
  tc.draw(gs.arrays(segment, { minSize: 1, maxSize: 4 }));

const drawTrailing = (tc: hegel.TestCase) =>
  tc.draw(gs.sampledFrom(["", "/", "//"]));

const absolute = (segments: readonly string[], trailing: string) =>
  `/${segments.join("/")}${trailing}`;

test("a checkout other than the chat's project is named by its last path segment", () => {
  hegel.test((tc) => {
    const worktree = drawSegments(tc);
    const project = drawSegments(tc);
    tc.assume(worktree.join("/") !== project.join("/"));

    expect(
      localChatWorktreeSlug(
        absolute(worktree, drawTrailing(tc)),
        absolute(project, drawTrailing(tc))
      )
    ).toBe(worktree[worktree.length - 1]);
  });
});

test("the chat's own project checkout has no worktree slug, whatever its trailing separators", () => {
  hegel.test((tc) => {
    const segments = drawSegments(tc);

    expect(
      localChatWorktreeSlug(
        absolute(segments, drawTrailing(tc)),
        absolute(segments, drawTrailing(tc))
      )
    ).toBeNull();
  });
});

test("a missing, blank or relative worktree path has no slug", () => {
  hegel.test((tc) => {
    const worktree = tc.draw(
      gs.sampledFrom<string | null | undefined>([
        null,
        undefined,
        "",
        "  ",
        "relative/dir",
      ])
    );

    expect(
      localChatWorktreeSlug(worktree, absolute(drawSegments(tc), ""))
    ).toBeNull();
  });
});
