import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import { required } from "../../../../test/required";
import type { WalkStep } from "../hunkWalk/walkSteps";
import type { WalkChapter } from "./reviewStory";
import { StoryQueue } from "./StoryQueue";

const PATHS = ["src/a/one.rs", "src/b/two.ts", "three.md", "lib/a/one.rs"];
afterEach(cleanup);

function drawStory(tc: hegel.TestCase) {
  const count = tc.draw(gs.integers({ minValue: 1, maxValue: 10 }));
  const steps = Array.from({ length: count }, (_, n) => ({
    id: `s${String(n)}`, path: tc.draw(gs.sampledFrom(PATHS)), fingerprint: `fp${String(n)}`,
    rows: [{ kind: "add", text: "x", oldLine: null, newLine: n + 1, noNewline: false }],
  }) as unknown as WalkStep);
  const chapters: WalkChapter[] = [];
  let numbered = 0;
  for (const step of steps) {
    if (!chapters.length || tc.draw(gs.booleans())) {
      const kind = tc.draw(gs.sampledFrom(["story", "story", "unplaced", "new"] as const));
      chapters.push({ title: `Chapter ${String(chapters.length)}`, summary: "", number: kind === "story" ? ++numbered : null, kind, entries: [] });
    }
    const why = tc.draw(gs.sampledFrom([null, `why ${step.id}`, `**why** \`${step.id}\``, `First ${step.id}. Second.`]));
    required(chapters.at(-1)).entries.push({ step, why, changed: false });
  }
  const reviewed = new Set(steps.filter(() => tc.draw(gs.booleans())).map((s) => s.id));
  return { count, chapters, reviewed, current: required(steps[tc.draw(gs.integers({ minValue: 0, maxValue: count - 1 }))]) };
}

test("outline lists every chapter and current chapter lists its hunks by file", () => {
  hegel.test((tc) => {
    cleanup();
    const { count, chapters, reviewed, current } = drawStory(tc);
    const goToStep = vi.fn(), scrolled: Element[] = [];
    Element.prototype.scrollIntoView = function (this: Element) { scrolled.push(this); };
    render(<StoryQueue listRef={null} chapters={chapters} walk={{ step: current, reviewed, goToStep }} />);
    expect(screen.getByText(`${String(reviewed.size)}/${String(count)} reviewed`)).toBeInTheDocument();
    const rows = within(screen.getByRole("list", { name: "Story" })).getAllByRole("button");
    let told = 0;
    const names = chapters.map((c) => (c.kind === "story" ? `${String(++told)} · ${c.title}` : c.title));
    const here = chapters.findIndex((c) => c.entries.some((e) => e.step === current));
    expect(scrolled[0]).toBe(rows[here]);
    chapters.forEach((c, i) => {
      const done = c.entries.filter((e) => reviewed.has(e.step.id)).length;
      expect(rows[i]).toHaveAccessibleName(`${required(names[i])}, ${String(done)} of ${String(c.entries.length)} reviewed`);
      expect(required(rows[i]).getAttribute("aria-current")).toBe(i === here ? "true" : null);
      goToStep.mockClear(); fireEvent.click(required(rows[i]));
      expect(goToStep).toHaveBeenCalledWith(required(c.entries.find((e) => !reviewed.has(e.step.id)) ?? c.entries[0]).step);
    });
    const cur = required(chapters[here]), open = screen.getByRole("list", { name: required(names[here]) });
    const listed = within(open).getAllByRole("button");
    expect(listed.map((b) => b.textContent)).toEqual(cur.entries.map((e) =>
      `${reviewed.has(e.step.id) ? "✓Reviewed" : ""}${e.why?.replace(/\*\*|`/g, "") ?? `L${String(Number(e.step.id.slice(1)) + 1)}`}`
    ));
    const currents = open.querySelectorAll('[aria-current="step"]');
    expect(screen.getAllByRole("button").filter((b) => b.tabIndex === 0)).toEqual([currents[0]]);
    expect(listed.indexOf(currents[0] as HTMLElement)).toBe(cur.entries.findIndex((e) => e.step === current));
    const idx = tc.draw(gs.integers({ minValue: 0, maxValue: cur.entries.length - 1 }));
    goToStep.mockClear(); fireEvent.click(required(listed[idx]));
    expect(goToStep).toHaveBeenCalledWith(required(cur.entries[idx]).step);
  }, { testCases: 100 });
});
