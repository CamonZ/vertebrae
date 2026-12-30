import { useId, useRef, useState, type FormEvent, type MouseEvent } from "react";
import { commands } from "../../bindings";
import type { JsonValue, UserQuestion } from "../../bindings";
import { returnFocusToComposer } from "../../hooks/useKeepFocus";
import type { ChatMessage } from "../../stores/chatStore";
import {
  chooseOption,
  chooseOther,
  draftAnswers,
  EMPTY_DRAFT,
  type QuestionDraft,
  type QuestionDrafts,
  writeOther,
} from "./questionDraft";

type UserQuestionMessage = Extract<ChatMessage, { kind: "user_question" }>;
type Answers = Record<string, string>;
type Decision = Pick<
  Parameters<typeof commands.resolvePermissionRequest>[0],
  "behavior" | "message" | "updated_input"
>;
type Submission =
  | { kind: "idle" }
  | { kind: "sending" }
  | { kind: "failed"; error: string; retryable: boolean };

interface UserQuestionTurnProps {
  message: UserQuestionMessage;
  agentName: string;
  sessionAvailable: boolean;
  onResolved: (requestId: string, answers?: Answers) => void;
  onUnavailable?: (requestId: string) => void;
}

export function UserQuestionTurn(props: UserQuestionTurnProps) {
  const { message } = props;
  const [drafts, setDrafts] = useState<QuestionDrafts>({});
  const draft = draftAnswers(message.questions, drafts);

  if (message.status !== "pending") {
    return <SettledQuestion message={message} answers={message.answers ?? draft} />;
  }
  return <PendingQuestion {...props} drafts={drafts} answers={draft} onDraft={setDrafts} />;
}

function useSubmission({ message, sessionAvailable, onResolved, onUnavailable }: UserQuestionTurnProps) {
  const [submission, setSubmission] = useState<Submission>({ kind: "idle" });
  const actionable = sessionAvailable && submission.kind !== "sending";

  const send = async (decision: Decision, answers?: Answers) => {
    if (!actionable) return false;
    setSubmission({ kind: "sending" });

    try {
      const result = await commands.resolvePermissionRequest({ request_id: message.requestId, ...decision });
      if (result.status === "ok") {
        onResolved(message.requestId, answers);
        return true;
      }

      const retryable = result.error.kind !== "unavailable" && result.error.kind !== "not_found";
      setSubmission({ kind: "failed", error: result.error.message, retryable });
      if (!retryable) onUnavailable?.(message.requestId);
    } catch (cause) {
      const error = cause instanceof Error ? cause.message : "The answer could not be sent.";
      setSubmission({ kind: "failed", error, retryable: true });
    }
    return false;
  };

  return { submission, actionable, send };
}

function PendingQuestion({
  drafts,
  answers,
  onDraft,
  ...props
}: UserQuestionTurnProps & {
  drafts: QuestionDrafts;
  answers: Answers;
  onDraft: (drafts: QuestionDrafts) => void;
}) {
  const { message, agentName } = props;
  const { submission, actionable, send } = useSubmission(props);
  const approval = message.presentation === "approval";
  const sending = submission.kind === "sending";
  const answered = message.questions.filter(({ question }) => answers[question]).length;
  const complete = message.questions.length > 0 && answered === message.questions.length;

  const submit = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (!complete) return;

    const pane = event.currentTarget.closest("[data-pane-id]");
    const updatedInput = { questions: message.originalQuestions, answers } as JsonValue;
    const sent = await send({ behavior: "allow", message: null, updated_input: updatedInput }, answers);

    if (sent) returnFocusToComposer(pane);
  };

  const returnError = () =>
    void send({
      behavior: "deny",
      message: message.inputError ?? "Invalid AskUserQuestion input",
      updated_input: null,
    });

  return (
    <section className="needs-you-card" aria-label={`Question from ${agentName}`}>
      <header className="needs-you-head">
        <p className="needs-you-eyebrow">
          {agentName} needs your {approval ? "approval" : "answer"}
        </p>
      </header>

      {message.inputError ? (
        <>
          <p className="needs-you-error">This question could not be displayed: {message.inputError}</p>
          <div className="needs-you-actions">
            <button type="button" className="needs-you-btn" data-danger="" disabled={!actionable} onClick={returnError}>
              {sending ? "Returning error…" : `Return error to ${agentName}`}
            </button>
          </div>
        </>
      ) : (
        <form className="question-form" onSubmit={(event) => void submit(event)}>
          {message.questions.map((question, index) => (
            <QuestionField
              key={`${question.question}-${String(index)}`}
              name={`${message.requestId}-${String(index)}`}
              question={question}
              draft={drafts[index] ?? EMPTY_DRAFT}
              allowsOther={!message.presentation}
              disabled={!actionable}
              onDraft={(draft) => { onDraft({ ...drafts, [index]: draft }); }}
            />
          ))}

          <div className="needs-you-actions">
            <button type="submit" className="needs-you-btn" data-primary="" disabled={!actionable || !complete}>
              {sending ? "Sending…" : submitLabel(message.questions.length, approval)}
            </button>
            {message.questions.length > 1 && (
              <span className="question-progress" role="status">
                {answered} of {message.questions.length} answered
              </span>
            )}
          </div>
        </form>
      )}

      {submission.kind === "failed" && (
        <p role="alert" className="needs-you-error">
          {submission.retryable
            ? `Not sent. Nothing was lost, so you can try again. Details: ${submission.error}`
            : submission.error}
        </p>
      )}
    </section>
  );
}

function submitLabel(count: number, approval: boolean) {
  if (approval) return "Confirm choice";
  return count > 1 ? "Send answers" : "Send answer";
}

function QuestionField({
  name,
  question,
  draft,
  allowsOther,
  disabled,
  onDraft,
}: {
  name: string;
  question: UserQuestion;
  draft: QuestionDraft;
  allowsOther: boolean;
  disabled: boolean;
  onDraft: (draft: QuestionDraft) => void;
}) {
  const promptId = useId();
  const choiceType = question.multi_select ? "checkbox" : "radio";
  const hasOptions = question.options.length > 0;
  const write = (text: string) => { onDraft(writeOther(draft, text)); };

  return (
    <fieldset className="question-field" aria-labelledby={promptId} disabled={disabled}>
      <div id={promptId} className="question-prompt">
        {question.header && <span className="question-topic">{question.header}</span>}
        <span className="needs-you-title">{question.question}</span>
        {question.multi_select && <span className="question-topic">Choose any that apply</span>}
      </div>

      {question.options.map((option) => (
        <label key={option.label} className="question-option" data-focus-halo="within">
          <input
            type={choiceType}
            name={name}
            checked={draft.selected.includes(option.label)}
            onChange={() => { onDraft(chooseOption(question, draft, option.label)); }}
          />
          <span className="question-choice">
            <span>{option.label}</span>
            {option.description && <span className="question-detail">{option.description}</span>}
          </span>
        </label>
      ))}

      {allowsOther && hasOptions && (
        <OtherOption
          type={choiceType}
          name={name}
          draft={draft}
          onChoose={() => { onDraft(chooseOther(question, draft)); }}
          onWrite={write}
        />
      )}
      {allowsOther && !hasOptions && (
        <input
          type="text"
          className="question-text"
          aria-labelledby={promptId}
          placeholder="Write an answer…"
          value={draft.other}
          onChange={(event) => { write(event.target.value); }}
        />
      )}
    </fieldset>
  );
}

function OtherOption({
  type,
  name,
  draft,
  onChoose,
  onWrite,
}: {
  type: "checkbox" | "radio";
  name: string;
  draft: QuestionDraft;
  onChoose: () => void;
  onWrite: (text: string) => void;
}) {
  const choiceId = useId();
  const textRef = useRef<HTMLInputElement>(null);

  const focusTextAfterPointer = (event: MouseEvent) => {
    const fromPointer = event.detail > 0;
    if (fromPointer && !draft.writing) requestAnimationFrame(() => textRef.current?.focus());
  };

  return (
    <div className="question-option" data-focus-halo={draft.writing ? undefined : "within"} onClick={focusTextAfterPointer}>
      <input
        id={choiceId}
        type={type}
        name={name}
        aria-label="Something else"
        checked={draft.writing}
        onChange={onChoose}
      />
      {draft.writing ? (
        <input
          ref={textRef}
          type="text"
          className="question-text"
          aria-label="Your own answer"
          placeholder="Write your own answer…"
          value={draft.other}
          onChange={(event) => { onWrite(event.target.value); }}
        />
      ) : (
        <label htmlFor={choiceId} className="question-choice">
          {draft.other.trim() || "Something else…"}
        </label>
      )}
    </div>
  );
}

function SettledQuestion({ message, answers }: { message: UserQuestionMessage; answers: Answers }) {
  const answered = message.status === "resolved";
  const approval = message.presentation === "approval";
  const outcome = answered ? (approval ? "Choice sent" : "Answered") : "Not sent";

  return (
    <section className="question-settled" aria-label={outcome}>
      <p className="question-outcome" role="status">
        <span aria-hidden="true">{answered ? "✓" : "–"}</span> {outcome}
      </p>

      <dl>
        {message.questions.map(({ question }, index) => (
          <div key={`${question}-${String(index)}`}>
            <dt>{question}</dt>
            {answers[question] && <dd>{answers[question]}</dd>}
          </div>
        ))}
      </dl>

      {!answered && (
        <p className="question-outcome">
          {approval
            ? "This approval is no longer available."
            : "This question is no longer open. Send a message to reply."}
        </p>
      )}
    </section>
  );
}
