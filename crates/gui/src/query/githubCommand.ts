import type { GithubFailure, Result } from "../bindings";
import { errorMessage } from "./commandResult";

export type GithubOutcome<T> = { ok: true; data: T } | { ok: false; failure: GithubFailure };

export async function settleGithubCommand<T>(
  command: () => Promise<Result<T, GithubFailure>>
): Promise<GithubOutcome<T>> {
  try {
    const result = await command();
    return result.status === "ok" ? { ok: true, data: result.data } : { ok: false, failure: result.error };
  } catch (error) {
    return {
      ok: false,
      failure: {
        kind: "other",
        message: errorMessage(error),
        retryAfterSecs: null,
      },
    };
  }
}

export class GithubCommandError extends Error {
  readonly failedAt = Date.now();
  readonly failure: GithubFailure;

  constructor(failure: GithubFailure) {
    super(failure.message);
    this.name = "GithubCommandError";
    this.failure = failure;
  }
}

export function githubFailureOf(error: unknown): GithubFailure {
  return error instanceof GithubCommandError
    ? error.failure
    : { kind: "other", message: errorMessage(error), retryAfterSecs: null };
}

export async function github<T>(run: () => Promise<Result<T, GithubFailure>>) {
  const result = await settleGithubCommand(run);
  if (!result.ok) throw new GithubCommandError(result.failure);
  return result.data;
}
