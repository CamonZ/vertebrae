import { expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { CodeViewHandle } from "@pierre/diffs/react";
import type { ReviewAnnotation } from "../../thread/toolChange/DiffCommentThread";
import { viewportAnchor } from "./viewportAnchor";

/*
 * The anchor against a drawn layout: files stacked in a scrolled view, each
 * with a heading pinned at the view's top while the file passes under it,
 * and rows of 20px. The oracle walks the rows in order and takes the first
 * whose middle is below both the view's top and its own file's heading.
 */

const ROW = 20;

function placed<T extends Element>(node: T, top: number, height: number): T {
  node.getBoundingClientRect = () =>
    ({ top, bottom: top + height, height }) as DOMRect;
  return node;
}

interface DrawnFile {
  path: string;
  heading: { top: number; height: number };
  rows: { line: number; top: number }[];
}

function drawFiles(tc: hegel.TestCase, viewTop: number): DrawnFile[] {
  const count = tc.draw(gs.integers({ minValue: 1, maxValue: 3 }));
  let at = viewTop - tc.draw(gs.integers({ minValue: 0, maxValue: 400 }));

  return Array.from({ length: count }, (_, index) => {
    const height = tc.draw(gs.integers({ minValue: 24, maxValue: 60 }));
    const lines = tc.draw(gs.integers({ minValue: 1, maxValue: 12 }));
    const start = at;
    at += height + lines * ROW;
    const end = at;
    return {
      path: `f${String(index)}.ts`,
      heading: {
        top: Math.min(Math.max(start, viewTop), end - height),
        height,
      },
      rows: Array.from({ length: lines }, (_, i) => ({
        line: i + 1,
        top: start + height + i * ROW,
      })),
    };
  });
}

function render(files: readonly DrawnFile[]) {
  return files.map((file) => {
    const element = document.createElement("div");
    const root = element.attachShadow({ mode: "open" });
    root.append(
      placed(
        document.createElement("div"),
        file.heading.top,
        file.heading.height
      )
    );
    root.firstElementChild?.setAttribute("data-diffs-header", "");

    const code = document.createElement("div");
    code.setAttribute("data-code", "");
    const content = document.createElement("div");
    content.setAttribute("data-content", "");
    for (const row of file.rows) {
      const node = placed(document.createElement("div"), row.top, ROW);
      node.setAttribute("data-line", String(row.line));
      content.append(node);
    }
    code.append(content);
    root.append(code);
    return { id: file.path, element };
  });
}

test("the anchor is the first row clear of the view's top and its file's pinned heading", () => {
  hegel.test(
    (tc) => {
      const viewTop = 100;
      const files = drawFiles(tc, viewTop);
      const container = placed(document.createElement("div"), viewTop, 800);
      const view = {
        getInstance: () => ({ getRenderedItems: () => render(files) }),
      } as unknown as CodeViewHandle<ReviewAnnotation, undefined>;

      const expected = files
        .flatMap((file) => {
          const clear = Math.max(
            viewTop,
            file.heading.top + file.heading.height
          );
          return file.rows
            .filter((row) => row.top + ROW / 2 > clear)
            .slice(0, 1)
            .map((row) => ({ path: file.path, line: row.line, side: "new" }));
        })
        .at(0);

      expect(viewportAnchor(view, container, (id) => id)).toEqual(
        expected ?? null
      );
    },
    { testCases: 200 }
  );
});
