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
  | { status: "error"; error: { message: string } };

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
        const message = error instanceof Error ? error.message : String(error);
        throw new LocalServerUnavailableError(message);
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
    });
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    throw new LocalServerUnavailableError(message);
  }
}

function unwrapRpcBody(
  op: string,
  body: LocalServerResponseEnvelope,
): unknown {
  if (body.status === "error") {
    throw new Error(body.error.message || `RPC ${op} failed`);
  }
  if (body.data.kind === "unit") {
    return undefined;
  }
  return (body.data as { value?: unknown }).value;
}

const CHAT_STREAM_OPS = new Set([
  "create_local_chat_session",
  "send_local_chat_message",
]);

/**
 * Send a typed RPC request to `POST /api/v1/rpc` and unwrap its `value`.
 */
export async function localServerRpc<T = unknown>(
  op: string,
  params?: Record<string, unknown>,
): Promise<T> {
  if (CHAT_STREAM_OPS.has(op) && testConnectionOverride === undefined) {
    await waitForLocalServerChatReady();
  }
  for (let attempt = 0; attempt < 2; attempt += 1) {
    const conn = await getLocalServerConnection(attempt > 0);
    const res = await postRpcOnce(conn, op, params);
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
): Promise<LocalServerResult<T>> {
  try {
    const data = await localServerRpc<T>(op, params);
    return { status: "ok", data };
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    return { status: "error", error: { message } };
  }
}

function extractErrorMessage(error: unknown): string {
  if (error instanceof Error) return error.message;
  if (
    typeof error === "object" &&
    error !== null &&
    "message" in error &&
    typeof (error as { message: unknown }).message === "string"
  ) {
    return (error as { message: string }).message;
  }
  return String(error);
}

/**
 * Send a typed RPC request, falling back ONLY when `local-server` is
 * unavailable (missing descriptor, connection refused, or network error).
 * Application/validation errors from a running `local-server` are returned
 * directly and never trigger the pre-daemon fallback.
 */
export async function localServerRpcWithFallback<T = unknown>(
  op: string,
  params: Record<string, unknown> | undefined,
  fallback: () => Promise<T>,
): Promise<LocalServerResult<T>> {
  try {
    return { status: "ok", data: await localServerRpc<T>(op, params) };
  } catch (error) {
    if (!(error instanceof LocalServerUnavailableError)) {
      return { status: "error", error: { message: extractErrorMessage(error) } };
    }
  }
  try {
    return { status: "ok", data: await fallback() };
  } catch (fallbackError) {
    if (fallbackError instanceof Error) throw fallbackError;
    return {
      status: "error",
      error: { message: extractErrorMessage(fallbackError) },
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
