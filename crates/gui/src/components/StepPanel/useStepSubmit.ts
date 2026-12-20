import { useState } from "react";
import type { StepType } from "../../bindings";
import { errorMessage } from "../../query";
import { serverErrorField, serverFieldMessage } from "./serverErrors";
import type { FieldErrors } from "./stepDraft";

type Outcome<T> = { options: T } | { errors: FieldErrors };

export function useStepSubmit(type: StepType) {
  const [errors, setErrors] = useState<FieldErrors>({});
  const [formError, setFormError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const submit = async <T,>(built: Outcome<T>, send: (options: T) => Promise<void>) => {
    if ("errors" in built) {
      setErrors(built.errors);
      setFormError("Fix the highlighted fields");
      return;
    }

    setBusy(true);
    setErrors({});
    setFormError(null);

    try {
      await send(built.options);
    } catch (cause) {
      const message = errorMessage(cause);
      const field = serverErrorField(message, type);

      if (field) setErrors({ [field]: serverFieldMessage(message) });
      setFormError(field ? "Fix the highlighted fields" : message);
    } finally {
      setBusy(false);
    }
  };

  const reset = () => {
    setErrors({});
    setFormError(null);
  };

  return { errors, formError, busy, submit, reset };
}
