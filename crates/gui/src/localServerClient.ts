/**
 * Authenticated loopback HTTP RPC client for `vtb-daemon`'s `local-server`.
 *
 * Discovers the loopback URL and per-boot 256-bit bearer token from the thin
 * desktop shell command `get_local_server_connection` (which reads
 * `<data_dir>/ipc/local-server.json`), then sends all Sacrum, project,
 * settings, workflow, execution, daemon-fleet, local-chat, catalog, review,
 * notification, tool-activity, and chat-attention calls directly to
 * `local-server`.
 */

import { invoke } from "@tauri-apps/api/core";
import {
  clearWsListenersForTests,
  waitForLocalServerChatReady,
} from "./localServerWs";
import { errorMessage } from "./query/commandResult";

export interface LocalServerConnection {
  protocolVersion: number;
  host: string;
  port: number;
  httpUrl: string;
  wsUrl: string;
  bootEpoch: number;
  pid: number;
  bearerToken: string;
}

export interface LocalServerApiError {
  /** The daemon's stable error code; absent when no daemon answer carried one. */
  code?: string;
  message: string;
}

export type LocalServerResultEnvelope =
  | { kind: "unit" }
  | { kind: string; value?: unknown };

export type LocalServerResponseEnvelope =
  | { status: "ok"; data: LocalServerResultEnvelope }
  | { status: "error"; error: LocalServerApiError };

export type LocalServerResult<T> =
  | { status: "ok"; data: T }
  | { status: "error"; error: LocalServerApiError };

let cachedConnection: LocalServerConnection | null = null;
let connectionPromise: Promise<LocalServerConnection> | null = null;
let testConnectionOverride: LocalServerConnection | null | undefined;
let testFetchOverride: typeof fetch | undefined;

export function setLocalServerConnectionForTests(
  conn: LocalServerConnection | null | undefined,
  fetchImpl?: typeof fetch,
): void {
  testConnectionOverride = conn;
  testFetchOverride = fetchImpl;
  cachedConnection = conn ?? null;
  connectionPromise = null;
}

export function resetLocalServerClientForTests(): void {
  testConnectionOverride = undefined;
  testFetchOverride = undefined;
  cachedConnection = null;
  connectionPromise = null;
  clearWsListenersForTests();
}

export class LocalServerUnavailableError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "LocalServerUnavailableError";
  }
}

/** An error the daemon answered with, as opposed to a failure to reach it. */
export class LocalServerRpcError extends Error {
  readonly code: string | undefined;

  constructor(message: string, code: string | undefined) {
    super(message);
    this.name = "LocalServerRpcError";
    this.code = code;
  }
}

function validateConnection(
  conn: LocalServerConnection | null | undefined,
): LocalServerConnection {
  if (!conn || typeof conn.httpUrl !== "string") {
    throw new LocalServerUnavailableError(
      "Local server connection unavailable",
    );
  }
  return conn;
}

export async function getLocalServerConnection(
  forceRefresh = false,
): Promise<LocalServerConnection> {
  if (testConnectionOverride !== undefined) {
    return validateConnection(testConnectionOverride);
  }
  if (!forceRefresh && cachedConnection) {
    return cachedConnection;
  }
  if (!forceRefresh && connectionPromise) {
    return connectionPromise;
  }
  connectionPromise = Promise.resolve(
    invoke<LocalServerConnection | null | undefined>(
      "get_local_server_connection",
    ),
  )
    .then(
      (conn) => {
        const valid = validateConnection(conn);
        cachedConnection = valid;
        return valid;
      },
      (error: unknown) => {
        throw new LocalServerUnavailableError(errorMessage(error));
      },
    )
    .finally(() => {
      connectionPromise = null;
    });
  return connectionPromise;
}

function getFetch(): typeof fetch {
  return testFetchOverride ?? globalThis.fetch;
}

async function postRpcOnce(
  conn: LocalServerConnection,
  op: string,
  params?: Record<string, unknown>,
  signal?: AbortSignal,
): Promise<Response> {
  const payload =
    params !== undefined && Object.keys(params).length > 0
      ? { op, params }
      : { op };
  try {
    return await getFetch()(`${conn.httpUrl}/api/v1/rpc`, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        Authorization: `Bearer ${conn.bearerToken}`,
      },
      body: JSON.stringify(payload),
      ...(signal ? { signal } : {}),
    });
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    throw new LocalServerUnavailableError(message);
  }
}

// LoadAcpTranscript uses a tagged ChatRuntimeSnapshot inside the RPC
// envelope. The GUI command contract exposes only the transcript entries.
function decodeAcpTranscript(kind: string, snapshot: unknown): unknown[] {
  if (
    kind === "chat_snapshot" &&
    typeof snapshot === "object" && snapshot !== null &&
    "kind" in snapshot && snapshot.kind === "acp_transcript" &&
    "data" in snapshot && Array.isArray(snapshot.data)
  ) {
    return snapshot.data;
  }
  throw new LocalServerRpcError("Invalid ACP transcript snapshot", "invalid_acp_transcript");
}

function unwrapRpcBody(
  op: string,
  body: LocalServerResponseEnvelope,
): unknown {
  if (body.status === "error") {
    throw new LocalServerRpcError(
      body.error.message || `RPC ${op} failed`,
      body.error.code,
    );
  }
  if (op === "load_acp_transcript") {
    return decodeAcpTranscript(body.data.kind, "value" in body.data ? body.data.value : undefined);
  }
  if (body.data.kind === "unit") {
    return undefined;
  }
  return (body.data as { value?: unknown }).value;
}

const CHAT_STREAM_OPS = new Set([
  "create_local_chat_session",
  "send_local_chat_message",
  "submit_local_chat_message",
]);

/**
 * Send a typed RPC request to `POST /api/v1/rpc` and unwrap its `value`.
 * Aborting `signal` drops the request, which cancels reads that support it.
 */
export async function localServerRpc<T = unknown>(
  op: string,
  params?: Record<string, unknown>,
  signal?: AbortSignal,
): Promise<T> {
  if (CHAT_STREAM_OPS.has(op) && testConnectionOverride === undefined) {
    await waitForLocalServerChatReady();
  }
  for (let attempt = 0; attempt < 2; attempt += 1) {
    const conn = await getLocalServerConnection(attempt > 0);
    const res = await postRpcOnce(conn, op, params, signal);
    if (res.status === 401 && attempt === 0) {
      cachedConnection = null;
      continue;
    }
    let body: LocalServerResponseEnvelope;
    try {
      body = (await res.json()) as LocalServerResponseEnvelope;
    } catch {
      throw new Error(`Local server returned HTTP ${String(res.status)}`);
    }
    return unwrapRpcBody(op, body) as T;
  }
  throw new Error(`Local server token rotated during RPC ${op}`);
}

/**
 * Send a typed RPC request and return the `tauri-specta` compatible Result union.
 */
export async function localServerRpcResult<T = unknown>(
  op: string,
  params?: Record<string, unknown>,
  signal?: AbortSignal,
): Promise<LocalServerResult<T>> {
  try {
    const data = await localServerRpc<T>(op, params, signal);
    return { status: "ok", data };
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    const code = error instanceof LocalServerRpcError ? error.code : undefined;
    return {
      status: "error",
      error: code === undefined ? { message } : { message, code },
    };
  }
}

export {
  dispatchWsEventPayload,
  emitLocalServerEvent,
  ensureLocalServerWebSocket,
  makeLocalServerEvent,
  stopLocalServerWebSocket,
  subscribeLocalServerEvent,
  type WsEventEnvelope,
  type WsTopic,
  waitForLocalServerChatReady,
} from "./localServerWs";
