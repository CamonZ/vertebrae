import { expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { localChatWorktreeSlug } from "./localChatSessionGroups";

const segment = gs.sampledFrom(["work", "vertebrae", "vertebrae-edb62f6f", "a b", "x.y"]);
const drawSegments = (tc: hegel.TestCase) => tc.draw(gs.arrays(segment, { minSize: 1, maxSize: 4 }));
const drawTrailing = (tc: hegel.TestCase) => tc.draw(gs.sampledFrom(["", "/", "//"]));
const absolute = (segments: readonly string[], trailing: string) => `/${segments.join("/")}${trailing}`;

test("worktree slug names distinct checkouts by last segment and returns null for own or invalid paths", () => {
  hegel.test((tc) => {
    const worktree = drawSegments(tc);
    const project = drawSegments(tc);
    const slug = localChatWorktreeSlug(absolute(worktree, drawTrailing(tc)), absolute(project, drawTrailing(tc)));
    expect(slug).toBe(worktree.join("/") === project.join("/") ? null : worktree.at(-1));

    const bad = tc.draw(gs.sampledFrom<string | null | undefined>([null, undefined, "", "  ", "relative/dir"]));
    expect(localChatWorktreeSlug(bad, absolute(project, ""))).toBeNull();
  });
});
