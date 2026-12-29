import { describe, expect, it } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { TestCase } from "@hegeldev/hegel";
import { applyEdit, editBetween, followEdit, selectionAfterInsert, transcriptEdit } from "./draftEdit";
import { clusters, drawRange, expectTranscript, TRANSCRIPTS, WORDS } from "../test/draftOracle";

const drawText = (tc: TestCase, max = 8) => tc.draw(gs.arrays(gs.sampledFrom(WORDS), { maxSize: max })).join("");

describe("a transcript's place in an edited draft", () => {
  it("follows the text around it through any edits, and replaces only the captured selection", () =>
    { hegel.test((tc) => {
      const draft = drawText(tc);
      let range = drawRange(tc, draft);
      // The oracle keeps the draft as the pieces on each side of the captured
      // selection and splices those, without comparing drafts or moving positions.
      let left = draft.slice(0, range.start);
      let selected = draft.slice(range.start, range.end);
      let right = draft.slice(range.end);

      const edits = tc.draw(gs.integers({ minValue: 0, maxValue: 8 }));
      for (let i = 0; i < edits; i++) {
        const before = left + selected + right;
        const { start, end } = drawRange(tc, before);
        const typed = drawText(tc, 3);
        const after = before.slice(0, start) + typed + before.slice(end);
        const selectionEnd = left.length + selected.length;
        if (end <= left.length) left = left.slice(0, start) + typed + left.slice(end);
        else if (start >= selectionEnd)
          right = right.slice(0, start - selectionEnd) + typed + right.slice(end - selectionEnd);
        else [left, selected, right] = [before.slice(0, start) + typed, "", before.slice(end)];

        const hint = { selection: { start, end }, caret: start + typed.length };
        range = followEdit(range, editBetween(before, after, hint));
        expect([after.slice(0, range.start), after.slice(range.start, range.end), after.slice(range.end)])
          .toEqual([left, selected, right]);
      }

      const transcript = tc.draw(gs.sampledFrom(TRANSCRIPTS));
      const text = left + selected + right;
      const edit = transcriptEdit(text, range, transcript);
      if (transcript.trim() === "") expect(edit).toBeNull();
      else expectTranscript(edit ? applyEdit(text, edit) : text, { left, right, transcript });
    }, { testCases: 500 }); });

  it("describes any change without splitting a character, even with nothing but the drafts to go by", () =>
    { hegel.test((tc) => {
      const before = drawText(tc);
      const after = drawText(tc);
      const edit = editBetween(before, after);
      expect(applyEdit(before, edit)).toBe(after);
      for (const part of [before.slice(0, edit.start), before.slice(edit.end), edit.inserted])
        expect(part).not.toMatch(/\p{Surrogate}/u);
    }, { testCases: 500 }); });

  it("finds which of several equal characters was deleted", () =>
    { hegel.test((tc) => {
      const before = "a".repeat(tc.draw(gs.integers({ minValue: 1, maxValue: 8 })));
      const caret = tc.draw(gs.integers({ minValue: 1, maxValue: before.length }));
      const at = { start: caret, end: caret };
      expect(editBetween(before, before.slice(1), { selection: at, caret: caret - 1 }))
        .toEqual({ start: caret - 1, end: caret, inserted: "" });
    }, { testCases: 100 }); });

  it("keeps the user's selection on the same text", () =>
    { hegel.test((tc) => {
      const draft = drawText(tc);
      const range = drawRange(tc, draft);
      const selection = drawRange(tc, draft);
      const edit = transcriptEdit(draft, range, "spoken words");
      if (!edit) throw new Error("no edit");
      const after = applyEdit(draft, edit);
      const next = selectionAfterInsert(selection, edit);
      const selected = draft.slice(selection.start, selection.end);

      const apart = selection.end <= range.start || selection.start >= range.end;
      if (selected && apart) expect(after.slice(next.start, next.end)).toBe(selected);
      else if (!selected && selection.end < range.start) expect(next).toEqual(selection);
      else if (!selected && selection.start >= range.end)
        expect(after.slice(next.start)).toBe(draft.slice(selection.start));
      else expect(next.end).toBeGreaterThanOrEqual(next.start);
    }, { testCases: 500 }); });

  it.each([
    ["", 0, 0, " hello ", "hello"],
    ["fix", 3, 3, "the bug", "fix the bug"],
    ["fix ", 4, 4, "the bug", "fix the bug"],
    ["now", 0, 0, "fix it", "fix it now"],
    ["a, b", 1, 1, "x", "a x, b"],
    ["()", 1, 1, "aside", "(aside)"],
    ["¿?", 1, 1, "qué", "¿qué?"],
    ["one\ntwo", 4, 4, "and", "one\nand two"],
    ["done", 4, 4, ", thanks", "done, thanks"],
    ["keep old text", 5, 8, "new", "keep new text"],
    ["👩‍💻👩‍💻", 5, 5, "😀", "👩‍💻 😀 👩‍💻"],
  ])("spaces %j [%i, %i) + %j", (draft, start, end, transcript, expected) => {
    const edit = transcriptEdit(draft, { start, end }, transcript);
    expect(edit && applyEdit(draft, edit)).toBe(expected);
  });

  it("only draws positions between whole characters", () => {
    expect(clusters("a👩‍💻e\u0301")).toEqual([0, 1, 6, 8]);
  });
});
