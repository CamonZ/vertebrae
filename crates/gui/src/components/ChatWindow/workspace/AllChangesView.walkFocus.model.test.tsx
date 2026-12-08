import {
  act,
  cleanup,
  fireEvent,
  render,
  within,
} from "@testing-library/react";
import {
  forwardRef,
  useEffect,
  useImperativeHandle,
  useMemo,
  useState,
  type ReactNode,
  type Ref,
} from "react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { CodeViewDiffItem } from "@pierre/diffs/react";
import type { WorktreeChange } from "../../../bindings";
import type { preparePatches } from "../../thread/toolChange/preparePatches";
import {
  parsePatch,
  type HunkRow,
} from "../../thread/toolChange/diffLineMapper";
import AllChangesView, { type JumpTarget } from "./AllChangesView";
import { LINE_FOCUS_ATTRIBUTE } from "./lineFocus";
import { stepFocus, stepStart, type WalkStep } from "./hunkWalk/walkSteps";
import { drawComparison } from "./walkFocus.fixture";

/*
 * The walk driving Changes' one diff, against a model: generated
 * comparisons of modified files (hunks with context) and new files (cut
 * into pieces), and sequences of walk moves, queue picks, folds by hand
 * and viewed marks. After every action the diff holds every file; after a
 * move it scrolled the step's top to the top of the view and its file is
 * open and unviewed; and on every drawn row the focus mark sits exactly on
 * the current step's rows, on no other step's and in no other file.
 *
 * Pierre stand-in: each open file's rows (from its own patch) in a shadow
 * root, as line-number and code cells sharing an index; folded files draw
 * no rows. It reports a render after each commit, as Pierre's
 * `onPostRender` does, and records scrolls.
 */

const scrollTo = vi.fn();
const rowsByPath = new Map<string, readonly HunkRow[]>();
const drawn = new Map<string, ReturnType<typeof draw>>();

vi.mock("@pierre/diffs/react", async (importOriginal) => {
  const original = await importOriginal<typeof import("@pierre/diffs/react")>();
  return {
    ...original,
    CodeView: forwardRef(function CodeView(
      props: {
        items: readonly CodeViewDiffItem[];
        options: { onPostRender?(node: HTMLElement, instance: unknown): void };
        renderCustomHeader(item: CodeViewDiffItem): ReactNode;
        containerRef?: Ref<HTMLDivElement>;
      },
      ref
    ) {
      const rendered = () =>
        props.items.flatMap((item) => {
          if (item.collapsed) {
            drawn.delete(item.id);
            return [];
          }
          const known = drawn.get(item.id) ?? draw(item);
          drawn.set(item.id, known);
          return [known];
        });

      useImperativeHandle(ref, () => ({
        scrollTo,
        getInstance: () => ({ getRenderedItems: rendered }),
      }));
      useEffect(() => {
        for (const item of rendered())
          props.options.onPostRender?.(item.element, {});
      });

      return (
        <div ref={props.containerRef}>
          {props.items.map((item) => (
            <section
              key={item.id}
              aria-label={`diff ${item.id}`}
              data-collapsed={item.collapsed ? "" : undefined}
            >
              {props.renderCustomHeader(item)}
            </section>
          ))}
        </div>
      );
    }),
  };
});

function draw(item: CodeViewDiffItem) {
  const path = item.id;
  const rows = rowsByPath.get(path) ?? [];
  const element = document.createElement("div");
  const column = document.createElement("div");
  column.setAttribute("data-code", "");
  column.setAttribute("data-unified", "");
  rows.forEach((row, index) => {
    for (const cell of ["data-column-number", "data-line"]) {
      const node = document.createElement("div");
      node.setAttribute(cell, "");
      node.setAttribute("data-line-index", [index, index].join(","));
      node.dataset.row = rowKey(row);
      column.append(node);
    }
  });
  element.attachShadow({ mode: "open" }).append(column);

  return {
    id: path,
    type: "diff" as const,
    item,
    element,
    instance: {
      getLineIndex: (line: number, side: "additions" | "deletions") => {
        const index = rows.findIndex(
          (row) => (side === "additions" ? row.newLine : row.oldLine) === line
        );
        return index < 0 ? undefined : [index, index];
      },
    },
  };
}

function present<T>(value: T | null | undefined): T {
  if (value == null) throw new Error("expected a rendered node");
  return value;
}

const rowKey = (row: HunkRow) => [row.kind, row.oldLine, row.newLine].join(":");

interface Walked {
  jumpTarget: JumpTarget | null;
  step: WalkStep | null;
}

function Changes({
  files,
  parsed,
  walked,
}: {
  files: readonly WorktreeChange[];
  parsed: ReturnType<typeof preparePatches>;
  walked: Walked;
}) {
  const [viewed, setViewed] = useState<ReadonlySet<string>>(new Set());
  const lineFocus = useMemo(
    () => walked.step && stepFocus(walked.step),
    [walked.step]
  );

  return (
    <AllChangesView
      files={files}
      parsedPatches={parsed}
      jumpTarget={walked.jumpTarget}
      lineFocus={lineFocus}
      onOpen={() => {}}
      viewedPaths={viewed}
      onViewedChange={(path, on) => {
        setViewed((current) => {
          const next = new Set(current);
          if (on) next.add(path);
          else next.delete(path);
          return next;
        });
      }}
    />
  );
}

beforeEach(() => {
  scrollTo.mockReset();
  vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => {
    callback(0);
    return 0;
  });
  vi.stubGlobal("cancelAnimationFrame", () => {});
});
afterEach(() => {
  cleanup();
  rowsByPath.clear();
  drawn.clear();
  vi.unstubAllGlobals();
});

test("walk moves scroll the one diff to the step, open its file and focus exactly its rows", () => {
  hegel.test(
    (tc) => {
      const { files, parsed, steps } = drawComparison(tc);
      rowsByPath.clear();
      drawn.clear();
      for (const file of files)
        rowsByPath.set(
          file.path,
          parsePatch(file.patch).flatMap((patch) =>
            patch.hunks.flatMap((hunk) => hunk.rows)
          )
        );

      let nonce = 0;
      let index = 0;
      const walkTo = (to: number): Walked => {
        index = to;
        const step = present(steps[to]);
        return {
          step,
          jumpTarget: {
            ...stepStart(step),
            nonce: ++nonce,
            keep: true,
            smooth: true,
          },
        };
      };
      const view = render(
        <Changes files={files} parsed={parsed} walked={walkTo(0)} />
      );
      const header = (path: string) =>
        present(
          view.container.querySelector<HTMLElement>(
            `[data-changes-path="${CSS.escape(path)}"]`
          )
        );
      const isOpen = (path: string) =>
        within(header(path))
          .getByRole("button", { name: `Toggle diff for ${path}` })
          .getAttribute("aria-expanded") === "true";

      const expectFocus = () => {
        const step = present(steps[index]);
        const own = new Set(step.rows.map(rowKey));
        expect(
          view.container.querySelectorAll("section[aria-label^='diff ']").length
        ).toBe(files.length);
        expect(
          view.container.querySelector(".changes-line-focus")
        ).not.toBeNull();
        for (const item of drawn.values())
          for (const row of present(
            item.element.shadowRoot
          ).querySelectorAll<HTMLElement>("[data-line]")) {
            const key = present(row.dataset.row);
            const marked = row.hasAttribute(LINE_FOCUS_ATTRIBUTE);
            expect(
              present(row.previousElementSibling).hasAttribute(
                LINE_FOCUS_ATTRIBUTE
              )
            ).toBe(marked);
            expect(marked, `${item.id} ${key}`).toBe(
              item.id === step.path && own.has(key)
            );
          }
      };

      const expectMoved = () => {
        const step = present(steps[index]);
        const start = stepStart(step);
        expect(scrollTo).toHaveBeenLastCalledWith({
          type: "line",
          id: step.path,
          lineNumber: start.line,
          side: start.side === "old" ? "deletions" : "additions",
          align: "start",
          behavior: "smooth-auto",
        });
        expect(isOpen(step.path)).toBe(true);
        expect(
          header(step.path).querySelector(".changes-viewed-button")
        ).toHaveAttribute("aria-pressed", "false");
      };

      act(() => {});
      expectMoved();
      expectFocus();

      const actions = tc.draw(gs.integers({ minValue: 1, maxValue: 12 }));
      for (let n = 0; n < actions; n++) {
        const action = tc.draw(
          gs.sampledFrom(["move", "pick", "fold", "viewed"] as const)
        );
        if (action === "move" || action === "pick") {
          const to =
            action === "pick"
              ? tc.draw(
                  gs.integers({ minValue: 0, maxValue: steps.length - 1 })
                )
              : Math.min(
                  Math.max(index + (tc.draw(gs.booleans()) ? 1 : -1), 0),
                  steps.length - 1
                );
          view.rerender(
            <Changes files={files} parsed={parsed} walked={walkTo(to)} />
          );
          act(() => {});
          expectMoved();
        } else {
          const path = tc.draw(gs.sampledFrom(files.map((file) => file.path)));
          const button = within(header(path)).getByRole("button", {
            name:
              action === "fold" ? `Toggle diff for ${path}` : /^(✓ )?Viewed$/,
          });
          act(() => {
            fireEvent.click(button);
          });
        }
        expectFocus();
      }
    },
    { testCases: 60 }
  );
});
