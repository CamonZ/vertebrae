export function commandErrorMessage(error: unknown): string {
  if (error instanceof Error) return error.message;
  if (typeof error === "string") return error;
  if (typeof error === "object" && error !== null) {
    if ("message" in error && typeof error.message === "string") {
      return error.message;
    }
    const [key, value] = Object.entries<unknown>({ ...error })[0] ?? [];
    if (typeof value === "string") return value;
    if (key) return key;
  }
  return "Local chat session failed";
}

export function commandErrorKind(error: unknown): string | null {
  if (typeof error !== "object" || error === null) return null;
  return Object.keys(error)[0] ?? null;
}

export function isSessionNotFoundError(error: unknown): boolean {
  return commandErrorKind(error) === "SessionNotFound" || /\bSession not found: /.test(commandErrorMessage(error));
}

/** No daemon answered, so what was asked may still have been done. */
export function isUnansweredError(error: unknown): boolean {
  return error instanceof Error || (typeof error === "object" && error !== null && "message" in error && !("code" in error && error.code));
}
