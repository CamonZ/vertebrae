import { expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { chooseOption, chooseOther, draftAnswer, EMPTY_DRAFT, writeOther } from "./questionDraft";

const LABELS = ["Backend", "Frontend", "Docs"];
const OTHER = "Something else";
const WRITTEN = ["", "  ", "Canary", " Later "];

class AnswerSheet {
  private ticked = new Set<string>();
  private writing = false;
  private written = "";

  constructor(private readonly multiple: boolean) {}

  choose(label: string) {
    if (this.multiple) {
      if (!this.ticked.delete(label)) this.ticked.add(label);
      return;
    }
    this.ticked = new Set([label]);
    this.writing = false;
  }

  chooseOther() {
    this.writing = this.multiple ? !this.writing : true;
    if (!this.multiple) this.ticked.clear();
  }

  write(text: string) {
    if (this.writing) this.written = text;
  }

  read() {
    const parts = LABELS.filter((label) => this.ticked.has(label));
    if (this.writing && this.written.trim()) parts.push(this.written.trim());
    return parts.join(", ");
  }
}

test("a draft always reads as the choices and words the person last left in it", () => {
  hegel.test((tc) => {
    const multiple = tc.draw(gs.booleans());
    const question = {
      question: "Which?",
      header: "",
      multi_select: multiple,
      options: LABELS.map((label) => ({ label, description: "" })),
    };
    const actions = tc.draw(gs.arrays(gs.sampledFrom([...LABELS, OTHER, ...WRITTEN]), { maxSize: 30 }));

    const sheet = new AnswerSheet(multiple);
    let draft = EMPTY_DRAFT;
    for (const action of actions) {
      if (LABELS.includes(action)) {
        sheet.choose(action);
        draft = chooseOption(question, draft, action);
      } else if (action === OTHER) {
        sheet.chooseOther();
        draft = chooseOther(question, draft);
      } else if (draft.writing) {
        sheet.write(action);
        draft = writeOther(draft, action);
      }

      expect(draftAnswer(question, draft)).toBe(sheet.read());
      if (!multiple) expect(draft.selected.length + Number(draft.writing)).toBeLessThanOrEqual(1);
    }
  });
});
