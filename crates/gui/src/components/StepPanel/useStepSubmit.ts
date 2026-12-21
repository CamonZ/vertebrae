import { useEffect, useRef, useState } from "react";
import { errorMessage } from "../../query";
import { serverErrorField, serverFieldMessage } from "./serverErrors";
import type { FieldErrors, StepDraft } from "./stepDraft";

const FIX_FIELDS = "Fix the highlighted fields";

type Outcome<T> = { options: T } | { errors: FieldErrors };

interface Failure {
  errors: FieldErrors;
  message: string;
}

interface Attempt {
  draft: StepDraft;
  rejection: Failure | null;
}

function serverFailure(cause: unknown, draft: StepDraft): Failure {
  const message = errorMessage(cause);
  const field = serverErrorField(message, draft);

  return field ? { errors: { [field]: serverFieldMessage(message, field) }, message: FIX_FIELDS } : { errors: {}, message };
}

function currentFailure<T>(attempt: Attempt | null, draft: StepDraft, built: Outcome<T>): Failure | null {
  if (!attempt) return null;
  if ("errors" in built) return { errors: built.errors, message: FIX_FIELDS };

  return attempt.draft === draft ? attempt.rejection : null;
}

export function useStepSubmit<T>(draft: StepDraft, built: Outcome<T>, send: (options: T) => Promise<void>) {
  const fieldsRef = useRef<HTMLDivElement>(null);
  const [attempt, setAttempt] = useState<Attempt | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    const firstError = fieldsRef.current?.querySelector("[data-field-error]");
    (firstError as Partial<HTMLElement> | null | undefined)?.scrollIntoView?.({ block: "center" });
  }, [attempt]);

  const submit = async () => {
    if (busy) return;

    setAttempt({ draft, rejection: null });
    if ("errors" in built) return;

    setBusy(true);

    try {
      await send(built.options);
    } catch (cause) {
      setAttempt({ draft, rejection: serverFailure(cause, draft) });
    } finally {
      setBusy(false);
    }
  };

  const failure = currentFailure(attempt, draft, built);

  return { fieldsRef, busy, submit, errors: failure?.errors ?? {}, formError: failure?.message ?? null };
}
