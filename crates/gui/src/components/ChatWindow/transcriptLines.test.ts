import { required } from "../../test/required";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { caretBox, caretPoint, lastVisibleLine, locate, measureLines, move, moveLine, pointAt, readItem, transcriptItems, type CaretPosition, type Motion } from "./transcriptLines";
import { TRANSCRIPT_HTML, installTranscriptLayout, layout, layoutText, layoutTranscript, uninstallTranscriptLayout } from "../../test/transcriptLayout";

let content: HTMLElement;
function mount(html: string) {
  content = document.createElement("div");
  content.innerHTML = html;
  document.body.append(content);
}
const at = (itemIndex: number, index: number, after = false): CaretPosition => {
  const items = transcriptItems(content);
  return { items, itemIndex, item: readItem(required(items[itemIndex])), index, after };
};
const where = (p: CaretPosition) => [p.itemIndex, p.index];
const walk = (from: CaretPosition, motion: Motion, dir: -1 | 1, times: number) => {
  const stops: number[][] = [];
  let pos = from;
  for (let i = 0; i < times; i++) { pos = move(pos, motion, dir); stops.push(where(pos)); }
  return stops;
};

beforeEach(() => { installTranscriptLayout(); mount(TRANSCRIPT_HTML); layoutTranscript(content); });
afterEach(() => { vi.restoreAllMocks(); uninstallTranscriptLayout(); content.remove(); });

describe("transcriptLines", () => {
  it("extracts text items, paragraph breaks, points, and wrapped visual lines", () => {
    expect(transcriptItems(content).map((i) => i.className)).toEqual(["ev-text", "evprose"]);
    const item = readItem(required(transcriptItems(content)[1]));
    expect(item.text).toBe("first line second\n  item one");
    expect(item.breaks).toEqual([17]);
    expect(pointAt(item, 17)).toEqual({ node: required(content.querySelector("p")).firstChild, offset: 17 });
    expect(pointAt(item, 18)).toEqual({ node: required(content.querySelector("li")).firstChild, offset: 0 });
    expect(measureLines(item).map(({ start, end, top }) => [start, end, top])).toEqual([[0, 11, 80], [11, 17, 100], [18, 28, 120]]);
  });

  it("handles character, word, paragraph, lineboundary, item, and document motions", () => {
    expect(walk(at(0, 10), "character", 1, 2)).toEqual([[0, 11], [1, 0]]);
    expect(walk(at(1, 16), "character", 1, 2)).toEqual([[1, 17], [1, 18]]);
    expect(walk(at(1, 0), "character", -1, 1)).toEqual([[0, 11]]);

    expect(walk(at(1, 0), "word", 1, 4)).toEqual([[1, 5], [1, 10], [1, 17], [1, 24]]);
    expect(walk(at(1, 0), "word", -1, 2)).toEqual([[0, 6], [0, 0]]);
    expect(walk(at(1, 3), "paragraph", 1, 3)).toEqual([[1, 17], [1, 28], [1, 28]]);
    expect(walk(at(1, 28), "paragraph", -1, 3)).toEqual([[1, 18], [1, 0], [0, 0]]);

    const end = move(at(1, 3), "lineboundary", 1);
    expect([end.index, end.after]).toEqual([11, true]);
    expect(caretBox(end)).toMatchObject({ left: 188, right: 197, top: 80 });
    expect(move(end, "lineboundary", -1).index).toBe(0);
    expect(caretBox(at(1, 11))).toMatchObject({ left: 100, right: 108, top: 100 });
    expect(caretBox(at(1, 17))).toMatchObject({ left: 148, top: 100 });

    expect(walk(at(1, 3), "item", 1, 2)).toEqual([[1, 28], [1, 28]]);
    expect(walk(at(1, 3), "item", -1, 3)).toEqual([[1, 0], [0, 0], [0, 0]]);
    expect(where(move(at(0, 11), "item", 1))).toEqual([1, 28]);
    expect(where(move(at(1, 3), "document", -1))).toEqual([0, 0]);
    expect(where(move(at(0, 3), "document", 1))).toEqual([1, 28]);

    content.remove(); mount(`<div class="ev-text">I’d go</div>`);
    layoutText(required(content.querySelector(".ev-text")), 0);
    expect(walk(at(0, 0), "word", 1, 2)).toEqual([[0, 3], [0, 6]]);
  });

  it("moves vertically by column across paragraphs, shorter lines, and table cells", () => {
    const down = moveLine(at(1, 3), 1, 124);
    expect(where(down)).toEqual([1, 14]);
    expect(where(moveLine(down, 1, 124))).toEqual([1, 21]);
    expect(where(moveLine(at(1, 3), -1, 124))).toEqual([0, 3]);
    expect(where(moveLine(at(0, 3), -1, 124))).toEqual([0, 3]);
    const up = moveLine(at(1, 14), -1, 400);
    expect([up.index, up.after]).toEqual([11, true]);
    expect(where(moveLine(at(1, 3), 1, 400))).toEqual([1, 17]);

    content.remove();
    mount(`<div class="evprose"><table><tr><td>name</td><td>value</td></tr><tr><td>b</td><td>c</td></tr></table><p>after</p></div>`);
    const cells = content.querySelectorAll("td");
    layoutText(required(cells[0]), 0, [], 100); layoutText(required(cells[1]), 0, [], 300);
    layoutText(required(cells[2]), 20, [], 100); layoutText(required(cells[3]), 20, [], 300);
    layoutText(required(content.querySelector("p")), 40);
    layout(required(content.querySelector(".evprose")), { left: 100, top: 0, width: 400, height: 60 });
    const rowDown = moveLine(at(0, 7), 1, 316);
    expect(where(rowDown)).toEqual([0, 14]);
    expect(caretBox(rowDown)).toMatchObject({ left: 308, top: 20 });
    expect(where(moveLine(rowDown, 1, 316))).toEqual([0, 20]);
    expect(where(moveLine(at(0, 20), -1, 316))).toEqual([0, 14]);
  });

  it("locates last visible line and recovers remounted items by distance from end", () => {
    const vis = lastVisibleLine(content, { top: 0, bottom: 135, left: 80, right: 600 });
    expect(vis && where(vis)).toEqual([1, 11]);
    const reloc = locate(content, { item: document.createElement("div"), index: 5, after: false, fromEnd: 2 });
    expect(reloc && where(reloc)).toEqual([0, 5]);
    expect(reloc && caretPoint(reloc)).toEqual({ node: required(content.querySelector(".ev-text")).firstChild, offset: 5 });
  });
});
