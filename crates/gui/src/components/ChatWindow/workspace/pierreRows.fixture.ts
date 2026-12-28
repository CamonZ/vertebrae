import type { CodeViewDiffItem } from "@pierre/diffs/react";
import type { HunkRow } from "../../thread/toolChange/diffLineMapper";

export const rowsByPath = new Map<string, readonly HunkRow[]>();
export const drawn = new Map<string, ReturnType<typeof draw>>();

export function draw(item: CodeViewDiffItem) {
  const rows = rowsByPath.get(item.id) ?? [];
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
  document.body.append(element);

  return {
    id: item.id,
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

export function forgetDrawn() {
  for (const item of drawn.values()) item.element.remove();
  drawn.clear();
}

export const rowKey = (row: HunkRow) =>
  [row.kind, row.oldLine, row.newLine].join(":");
