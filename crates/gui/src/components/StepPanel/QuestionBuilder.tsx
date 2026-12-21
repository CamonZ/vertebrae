import { useState } from "react";
import { Button } from "../atoms/Button";
import { Input } from "../atoms/Input";
import { SegmentedControl } from "../molecules/SegmentedControl";
import { moveItem } from "../WorkflowPanel/workflowSteps";
import { ChoiceField, CodeField, TextField } from "./fields";
import {
  newQuestion,
  nextQuestionId,
  QUESTION_TYPE_LABELS,
  QUESTION_TYPES,
  SCORE_LEVELS,
  switchQuestionsMode,
  type ChoiceOption,
  type Question,
  type QuestionsDraft,
  type QuestionType,
} from "./structuredQuestions";

const TYPE_OPTIONS = QUESTION_TYPES.map((type) => ({ value: type, label: QUESTION_TYPE_LABELS[type] }));

const MODES = [
  { value: "builder", label: "Builder" },
  { value: "raw", label: "JSON" },
] as const;

const replaceAt = <T,>(items: readonly T[], index: number, item: T): T[] => items.map((other, at) => (at === index ? item : other));

const removeAt = <T,>(items: readonly T[], index: number): T[] => items.filter((_, at) => at !== index);

function RowActions({ label, index, count, onMove, onRemove, minimum = 0 }: { label: string; index: number; count: number; onMove: (to: number) => void; onRemove: () => void; minimum?: number }) {
  return (
    <div className="flex flex-shrink-0 items-center gap-0.5">
      <Button size="sm" variant="ghost" aria-label={`Move ${label} up`} disabled={index === 0} onClick={() => { onMove(index - 1); }}>↑</Button>
      <Button size="sm" variant="ghost" aria-label={`Move ${label} down`} disabled={index === count - 1} onClick={() => { onMove(index + 1); }}>↓</Button>
      <Button size="sm" variant="ghost" aria-label={`Remove ${label}`} disabled={count <= minimum} onClick={onRemove}>×</Button>
    </div>
  );
}

function ChoiceOptions({ question, onChange }: { question: Question; onChange: (options: ChoiceOption[]) => void }) {
  const { options } = question;

  return (
    <fieldset className="flex flex-col gap-1.5">
      <legend className="mb-1 text-secondary text-[var(--color-fg-mute)]">Options</legend>
      {options.map((option, index) => (
        <div key={index} className="flex items-center gap-1.5">
          <div className="w-32 flex-shrink-0">
            <Input aria-label={`Option ${String(index + 1)} name`} mono placeholder="name" value={option.key} onChange={(event) => { onChange(replaceAt(options, index, { ...option, key: event.target.value })); }} />
          </div>
          <div className="min-w-0 flex-1">
            <Input aria-label={`Option ${String(index + 1)} description`} placeholder="When to pick it" value={option.description} onChange={(event) => { onChange(replaceAt(options, index, { ...option, description: event.target.value })); }} />
          </div>
          <RowActions label={`option ${String(index + 1)}`} index={index} count={options.length} minimum={1} onMove={(to) => { onChange(moveItem(options, index, to)); }} onRemove={() => { onChange(removeAt(options, index)); }} />
        </div>
      ))}
      <Button className="self-start" size="sm" variant="ghost" onClick={() => { onChange([...options, { key: "", description: "" }]); }}>Add option</Button>
    </fieldset>
  );
}

function ScoreLevels({ question, onChange }: { question: Question; onChange: (levels: string[]) => void }) {
  const { levels } = question;

  return (
    <fieldset className="flex flex-col gap-1.5">
      <legend className="mb-1 text-secondary text-[var(--color-fg-mute)]">Levels, lowest first</legend>
      {levels.map((level, index) => (
        <div key={index} className="flex items-center gap-1.5">
          <span className="w-5 flex-shrink-0 text-right font-mono text-meta text-[var(--color-fg-faint)]">{index}</span>
          <div className="min-w-0 flex-1">
            <Input aria-label={`Level ${String(index)}`} value={level} onChange={(event) => { onChange(replaceAt(levels, index, event.target.value)); }} />
          </div>
          <RowActions label={`level ${String(index)}`} index={index} count={levels.length} minimum={SCORE_LEVELS.min} onMove={(to) => { onChange(moveItem(levels, index, to)); }} onRemove={() => { onChange(removeAt(levels, index)); }} />
        </div>
      ))}
      <Button className="self-start" size="sm" variant="ghost" disabled={levels.length >= SCORE_LEVELS.max} onClick={() => { onChange([...levels, ""]); }}>Add level</Button>
    </fieldset>
  );
}

function QuestionCriteria({ question, onChange }: { question: Question; onChange: (question: Question) => void }) {
  if (question.type === "choice") return <ChoiceOptions question={question} onChange={(options) => { onChange({ ...question, options }); }} />;
  if (question.type === "score") return <ScoreLevels question={question} onChange={(levels) => { onChange({ ...question, levels }); }} />;

  return (
    <div className="grid grid-cols-2 gap-3">
      <TextField label="Yes means (optional)" value={question.yes} onChange={(yes) => { onChange({ ...question, yes }); }} />
      <TextField label="No means (optional)" value={question.no} onChange={(no) => { onChange({ ...question, no }); }} />
    </div>
  );
}

function QuestionCard({ question, index, count, onChange, onMove, onRemove }: { question: Question; index: number; count: number; onChange: (question: Question) => void; onMove: (to: number) => void; onRemove: () => void }) {
  const label = question.id || `question ${String(index + 1)}`;

  return (
    <li className="flex flex-col gap-3 rounded-[var(--radius-md)] border border-[var(--color-line)] p-3" data-testid="structured-question">
      <div className="flex items-end gap-2">
        <div className="grid flex-1 grid-cols-[minmax(0,1fr)_9rem] gap-3">
          <TextField label="Question id" mono value={question.id} onChange={(id) => { onChange({ ...question, id }); }} />
          <ChoiceField label="Answer type" value={question.type} options={TYPE_OPTIONS} onChange={(type) => { onChange({ ...question, type: type as QuestionType }); }} />
        </div>
        <RowActions label={label} index={index} count={count} onMove={onMove} onRemove={onRemove} />
      </div>
      <TextField label="Instructions" multiline value={question.instructions} onChange={(instructions) => { onChange({ ...question, instructions }); }} />
      <QuestionCriteria question={question} onChange={onChange} />
    </li>
  );
}

interface QuestionBuilderProps {
  value: QuestionsDraft;
  error: string | undefined;
  onChange: (value: QuestionsDraft) => void;
}

export function QuestionBuilder({ value, error, onChange }: QuestionBuilderProps) {
  const [switchError, setSwitchError] = useState<string | null>(null);
  const { list } = value;

  const switchMode = () => {
    const next = switchQuestionsMode(value);
    if ("error" in next) {
      setSwitchError(next.error);
      return;
    }

    setSwitchError(null);
    onChange(next);
  };

  const setList = (next: Question[]) => { onChange({ ...value, list: next }); };

  return (
    <section className="flex flex-col gap-2" aria-label="Questions" data-testid="question-builder">
      <div className="flex items-center justify-between">
        <span className="text-secondary text-[var(--color-fg-mute)]">Questions</span>
        <SegmentedControl ariaLabel="Questions editor" options={MODES} value={value.mode} onChange={(mode) => { if (mode !== value.mode) switchMode(); }} />
      </div>

      {switchError && <p role="alert" className="text-meta text-[var(--color-err)]">{switchError}</p>}

      {value.mode === "raw" ? (
        <CodeField key="raw" label="Questions JSON" lines={10} language="json" value={value.raw} onChange={(raw) => { onChange({ ...value, raw }); }} error={error} help="An object keyed by question id" />
      ) : (
        <>
          <ol className="flex flex-col gap-2">
            {list.map((question, index) => (
              <QuestionCard
                key={index}
                question={question}
                index={index}
                count={list.length}
                onChange={(next) => { setList(replaceAt(list, index, next)); }}
                onMove={(to) => { setList(moveItem(list, index, to)); }}
                onRemove={() => { setList(removeAt(list, index)); }}
              />
            ))}
          </ol>
          {error && <p className="text-meta text-[var(--color-err)]">{error}</p>}
          <Button className="self-start" size="sm" variant="secondary" onClick={() => { setList([...list, newQuestion(nextQuestionId(list))]); }}>Add question</Button>
        </>
      )}
    </section>
  );
}
