import type { UserQuestion } from "../../bindings";

export interface QuestionDraft {
  selected: readonly string[];
  writing: boolean;
  other: string;
}

export type QuestionDrafts = Readonly<Record<number, QuestionDraft>>;

export const EMPTY_DRAFT: QuestionDraft = { selected: [], writing: false, other: "" };

export function chooseOption(question: UserQuestion, draft: QuestionDraft, label: string): QuestionDraft {
  if (!question.multi_select) return { ...draft, selected: [label], writing: false };

  const selected = draft.selected.includes(label)
    ? draft.selected.filter((item) => item !== label)
    : [...draft.selected, label];
  return { ...draft, selected };
}

export function chooseOther(question: UserQuestion, draft: QuestionDraft): QuestionDraft {
  if (!question.multi_select) return { ...draft, selected: [], writing: true };

  return { ...draft, writing: !draft.writing };
}

export function writeOther(draft: QuestionDraft, other: string): QuestionDraft {
  return { ...draft, writing: true, other };
}

export function draftAnswer(question: UserQuestion, draft: QuestionDraft): string {
  const chosen = question.options.map((option) => option.label).filter((label) => draft.selected.includes(label));
  const written = draft.writing ? draft.other.trim() : "";
  return [...chosen, written].filter(Boolean).join(", ");
}

export function draftAnswers(questions: readonly UserQuestion[], drafts: QuestionDrafts): Record<string, string> {
  return Object.fromEntries(
    questions.map((question, index) => [question.question, draftAnswer(question, drafts[index] ?? EMPTY_DRAFT)])
  );
}
