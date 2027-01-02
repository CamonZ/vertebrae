import type { DaemonCommandError, DaemonErrorKind } from "../bindings";
import { CommandResultError } from "../query/commandResult";
import { queryClient, queryKeys } from "../query";

export const NO_BACKEND_ERROR = "No Sacrum backend connection is active.";

export const STALE_CONNECTION_MESSAGE =
  "The Sacrum connection changed while the request was in flight; the response was discarded.";

const STALE_CONNECTION_ERROR: DaemonCommandError = {
  code: "stale_connection",
  message: STALE_CONNECTION_MESSAGE,
};

const DAEMON_ERROR_KINDS: Record<DaemonErrorKind, true> = {
  no_backend: true,
  stale_connection: true,
  ambiguous_transport: true,
  malformed_response: true,
  unavailable: true,
  not_found: true,
  terminal_state: true,
  active_session: true,
  active_run: true,
  ownership_unknown: true,
  invalid_name: true,
  invalid_input: true,
  locations_unsupported: true,
  placement_policy_unsupported: true,
  policy_version_unsupported: true,
  location_unavailable: true,
  location_timed_out: true,
  unknown_refusal: true,
};

let previousSacrumIdentity: string | null = null;

export function retireDaemonQueriesForIdentity(identity: string | null): void {
  if (
    identity !== null &&
    previousSacrumIdentity !== null &&
    previousSacrumIdentity !== identity
  ) {
    queryClient.removeQueries({
      queryKey: queryKeys.daemons.all(previousSacrumIdentity),
    });
  }
  if (identity !== null) {
    previousSacrumIdentity = identity;
  }
}

export function resetDaemonConnectionScope(): void {
  previousSacrumIdentity = null;
}

export function assertCurrentDaemonSnapshot(
  captured: string,
  connectionId: string
): void {
  const currentIdentity =
    queryClient.getQueryData<string | null>(queryKeys.sacrumConnection()) ??
    null;
  if (connectionId !== captured || currentIdentity !== connectionId) {
    throw new CommandResultError(
      STALE_CONNECTION_MESSAGE,
      STALE_CONNECTION_ERROR
    );
  }
}

function isDaemonCommandError(cause: unknown): cause is DaemonCommandError {
  if (typeof cause !== "object" || cause === null) {
    return false;
  }
  if (!("code" in cause) || !("message" in cause)) {
    return false;
  }
  return (
    typeof cause.code === "string" &&
    typeof cause.message === "string" &&
    Object.prototype.hasOwnProperty.call(DAEMON_ERROR_KINDS, cause.code)
  );
}

export function daemonErrorKind(error: unknown): DaemonErrorKind | null {
  if (
    !(error instanceof CommandResultError) ||
    !isDaemonCommandError(error.cause)
  ) {
    return null;
  }
  return error.cause.code;
}

/** Kinds that mean "the operation may have been applied; never auto-retry". */
export function isAmbiguousDaemonError(kind: DaemonErrorKind | null): boolean {
  return kind === "ambiguous_transport" || kind === "malformed_response";
}

/**
 * Translate server refusal kinds into recovery guidance without moving policy
 * into the UI. The server remains authoritative; these messages only explain
 * why the requested control did not take effect.
 */
export function daemonActionErrorMessage(
  kind: DaemonErrorKind | null,
  message: string
): string {
  if (kind === "not_found") {
    return "This daemon is no longer available to this account. Refresh the fleet before trying again.";
  }
  if (kind === "stale_connection") {
    return STALE_CONNECTION_MESSAGE;
  }
  if (kind === "active_session") {
    return "The server refused to unregister this daemon because active work or a live session is still present. Drain the daemon first; no work was orphaned.";
  }
  if (kind === "ownership_unknown") {
    return "The server could not prove that this daemon has no active work, so it remains registered. Drain the daemon and try again; no work was orphaned.";
  }
  if (
    kind === "unknown_refusal" &&
    /unauthori[sz]ed|forbidden|permission|access denied/i.test(message)
  ) {
    return "The server denied this daemon operation. Your authorization may have changed; refresh the fleet and try again.";
  }
  return message;
}
