import {
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { WalkStep } from "../hunkWalk/walkSteps";
import type { WalkChapter } from "./reviewStory";
import { StoryQueue } from "./StoryQueue";

/*
 * The story's queue against generated chapters, marks, whys and current
 * steps:
 * - the outline lists every chapter in order, the story's numbered 1… as
 *   told and the app's unnumbered, each with its reviewed count, and the
 *   story's total; exactly the current step's chapter is current;
 * - only the current chapter's hunks are listed, in order, in runs of one
 *   file under its name (with the folders that tell apart files of one
 *   name in the chapter), each as its why (its range when it has none),
 *   the reviewed marked;
 * - exactly the current hunk is the current step, and the queue's one tab
 *   stop;
 * - a chapter goes to its first hunk not reviewed, else its first; a hunk
 *   goes to itself;
 * - the current chapter is scrolled into view; whys written in markdown
 *   show as one line of text.
 */

const PATHS = ["src/a/one.rs", "src/b/two.ts", "three.md", "lib/a/one.rs"];

afterEach(cleanup);

test("the outline lists every chapter; the current one lists its hunks by file", () =>
  hegel.test(
    (tc) => {
      cleanup();
      const count = tc.draw(gs.integers({ minValue: 1, maxValue: 12 }));
      const steps = Array.from(
        { length: count },
        (_, n) =>
          ({
            id: `s${n}`,
            path: tc.draw(gs.sampledFrom(PATHS)),
            fingerprint: `fp${n}`,
            rows: [
              {
                kind: "add",
                text: "x",
                oldLine: null,
                newLine: n + 1,
                noNewline: false,
              },
            ],
          }) as unknown as WalkStep
      );
      const chapters: WalkChapter[] = [];
      let numbered = 0;
      for (const step of steps) {
        if (!chapters.length || tc.draw(gs.booleans())) {
          const kind = tc.draw(
            gs.sampledFrom(["story", "story", "unplaced", "new"] as const)
          );
          chapters.push({
            title: `Chapter ${chapters.length}`,
            summary: "",
            number: kind === "story" ? ++numbered : null,
            kind,
            entries: [],
          });
        }
        const why = tc.draw(
          gs.sampledFrom([
            null,
            `why ${step.id}`,
            `**why** \`${step.id}\``,
            `First ${step.id}. Then a second sentence.`,
          ])
        );
        chapters.at(-1)!.entries.push({ step, why, changed: false });
      }
      const reviewed = new Set(
        steps.filter(() => tc.draw(gs.booleans())).map((s) => s.id)
      );
      const current =
        steps[tc.draw(gs.integers({ minValue: 0, maxValue: count - 1 }))];
      const goToStep = vi.fn();
      const scrolled: Element[] = [];
      Element.prototype.scrollIntoView = function (this: Element) {
        scrolled.push(this);
      };
      render(
        <StoryQueue
          listRef={null}
          chapters={chapters}
          walk={{ step: current, reviewed, goToStep }}
        />
      );

      expect(
        screen.getByText(`${reviewed.size}/${count} reviewed`)
      ).toBeInTheDocument();
      const outline = screen.getByRole("list", { name: "Story" });
      const rows = within(outline).getAllByRole("button");
      expect(rows).toHaveLength(chapters.length);
      let told = 0;
      const names = chapters.map((chapter) =>
        chapter.kind === "story"
          ? `${++told} · ${chapter.title}`
          : chapter.title
      );
      const here = chapters.findIndex((c) =>
        c.entries.some((e) => e.step === current)
      );
      expect(scrolled[0]).toBe(rows[here]);
      chapters.forEach((chapter, c) => {
        const done = chapter.entries.filter((e) => reviewed.has(e.step.id));
        expect(rows[c]).toHaveAccessibleName(
          `${names[c]}, ${done.length} of ${chapter.entries.length} reviewed`
        );
        expect(rows[c].getAttribute("aria-current")).toBe(
          c === here ? "true" : null
        );
        goToStep.mockClear();
        fireEvent.click(rows[c]);
        const first =
          chapter.entries.find((e) => !reviewed.has(e.step.id)) ??
          chapter.entries[0];
        expect(goToStep).toHaveBeenCalledWith(first.step);
      });

      const open = screen.getByRole("list", { name: names[here] });
      const runs: { path: string; ids: string[] }[] = [];
      for (const { step } of chapters[here].entries) {
        if (runs.at(-1)?.path === step.path) runs.at(-1)!.ids.push(step.id);
        else runs.push({ path: step.path, ids: [step.id] });
      }
      const fileLists = within(open).getAllByRole("list");
      expect(fileLists).toHaveLength(runs.length);
      const inChapter = new Set(runs.map((run) => run.path));
      runs.forEach((run, r) => {
        const twin =
          run.path.endsWith("one.rs") &&
          inChapter.has("src/a/one.rs") &&
          inChapter.has("lib/a/one.rs");
        const name = twin
          ? run.path.split("/").slice(-3).join("/")
          : run.path.split("/").at(-1)!;
        expect(fileLists[r]).toHaveAccessibleName(`${name} in ${names[here]}`);
        const hunks = within(fileLists[r]).getAllByRole("button");
        expect(hunks.map((b) => b.textContent)).toEqual(
          run.ids.map((id) => {
            const n = Number(id.slice(1));
            const entry = chapters[here].entries.find((e) => e.step.id === id)!;
            const why = entry.why?.replace(/\*\*|`/g, "") ?? "";
            return `${reviewed.has(id) ? "✓Reviewed" : ""}${why || `L${n + 1}`}`;
          })
        );
      });
      const listed = within(open).getAllByRole("button");
      expect(listed).toHaveLength(chapters[here].entries.length);
      const currents = open.querySelectorAll('[aria-current="step"]');
      expect(currents).toHaveLength(1);
      expect(
        screen.getAllByRole("button").filter((b) => b.tabIndex === 0)
      ).toEqual([currents[0]]);
      expect(listed.indexOf(currents[0] as HTMLElement)).toBe(
        chapters[here].entries.findIndex((e) => e.step === current)
      );
      const target =
        chapters[here].entries[
          tc.draw(
            gs.integers({
              minValue: 0,
              maxValue: chapters[here].entries.length - 1,
            })
          )
        ];
      goToStep.mockClear();
      fireEvent.click(listed[chapters[here].entries.indexOf(target)]);
      expect(goToStep).toHaveBeenCalledWith(target.step);
    },
    { testCases: 100 }
  ));
