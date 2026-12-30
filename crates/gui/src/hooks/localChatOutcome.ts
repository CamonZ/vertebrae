import {
  commandErrorMessage,
  isSessionNotFoundError,
  isUnansweredError,
} from "../utils/localChatCommandError";

/** How one attempt to hand a message to the daemon ended. */
export type Outcome =
  | { kind: "accepted"; streaming: boolean }
  | { kind: "rejected"; reason: string; uncertain: boolean }
  /** Taken back or held before the daemon was asked. */
  | { kind: "withdrawn" }
  /** The conversation moved on meanwhile, and nothing was sent. */
  | { kind: "busy" };

export const OFFLINE =
  "The Vertebrae daemon is not connected. Reconnect, then send this again.";
export const CLOSED =
  "The conversation was closed before this message was sent.";
export const BUSY: Outcome = { kind: "busy" };
export const WITHDRAWN: Outcome = { kind: "withdrawn" };

export const rejected = (reason: string, uncertain = false): Outcome => ({
  kind: "rejected",
  reason,
  uncertain,
});
export const refusal = (error: unknown) =>
  rejected(
    commandErrorMessage(error),
    isUnansweredError(error) && !isSessionNotFoundError(error)
  );
export const isAccepted = (outcome: Outcome) => outcome.kind === "accepted";
