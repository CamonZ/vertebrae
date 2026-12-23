/**
 * TypeScript discriminated union mirroring Rust `StreamFrame`
 * (`crates/chat-runtime/src/stream.rs`, `#[serde(tag = "kind", rename_all = "snake_case")]`).
 *
 * Enforces exhaustive handling of snapshots, ordered deltas, gaps, buffer
 * overflows, and host epoch changes in React projections.
 */

export type ResnapshotReason =
  | "buffer_overflow"
  | "epoch_changed"
  | "cursor_expired";

export type StreamFrame<S = unknown, E = unknown> =
  | { kind: "snapshot"; epoch: number; seq: number; state: S }
  | { kind: "delta"; epoch: number; seq: number; event: E }
  | { kind: "resnapshot_required"; reason: ResnapshotReason };

export interface StreamCursorState {
  readonly epoch: number;
  readonly seq: number;
  readonly snapshotApplied: boolean;
}

export interface StreamProjectionState<S, E> {
  readonly cursor: StreamCursorState;
  readonly state: S | null;
  readonly bufferedDeltas: ReadonlyArray<{ epoch: number; seq: number; event: E }>;
  readonly resnapshotReason: ResnapshotReason | null;
}

export function createStreamProjection<S, E>(): StreamProjectionState<S, E> {
  return {
    cursor: { epoch: 0, seq: 0, snapshotApplied: false },
    state: null,
    bufferedDeltas: [],
    resnapshotReason: null,
  };
}

function assertNever(value: never): never {
  throw new Error(`Unhandled StreamFrame variant: ${JSON.stringify(value)}`);
}

function resnapshotState<S, E>(
  state: S | null,
  reason: ResnapshotReason,
): StreamProjectionState<S, E> {
  return {
    cursor: { epoch: 0, seq: 0, snapshotApplied: false },
    state,
    bufferedDeltas: [],
    resnapshotReason: reason,
  };
}

function applyDeltaFrame<S, E>(
  projection: StreamProjectionState<S, E>,
  epoch: number,
  seq: number,
  event: E,
  applyDelta: (state: S, event: E) => S,
): StreamProjectionState<S, E> {
  if (!projection.cursor.snapshotApplied || projection.state === null) {
    return {
      ...projection,
      bufferedDeltas: [...projection.bufferedDeltas, { epoch, seq, event }],
    };
  }
  if (epoch !== projection.cursor.epoch) {
    return resnapshotState(projection.state, "epoch_changed");
  }
  if (seq <= projection.cursor.seq) {
    return projection;
  }
  if (seq === projection.cursor.seq + 1) {
    return {
      cursor: { epoch, seq, snapshotApplied: true },
      state: applyDelta(projection.state, event),
      bufferedDeltas: [],
      resnapshotReason: null,
    };
  }
  return resnapshotState(projection.state, "cursor_expired");
}

function applySnapshotFrame<S, E>(
  projection: StreamProjectionState<S, E>,
  epoch: number,
  seq: number,
  state: S,
  applyDelta: (state: S, event: E) => S,
): StreamProjectionState<S, E> {
  let next: StreamProjectionState<S, E> = {
    cursor: { epoch, seq, snapshotApplied: true },
    state,
    bufferedDeltas: [],
    resnapshotReason: null,
  };
  for (const pending of projection.bufferedDeltas) {
    next = applyDeltaFrame(next, pending.epoch, pending.seq, pending.event, applyDelta);
    if (next.resnapshotReason !== null) {
      return next;
    }
  }
  return next;
}

/**
 * Pure, exhaustive `(epoch, seq)` stream-frame projection reducer.
 * Mirrors `crates/chat-runtime/src/stream_cursor_core.rs::reconcile_frame`.
 */
export function reduceStreamFrame<S, E>(
  projection: StreamProjectionState<S, E>,
  frame: StreamFrame<S, E>,
  applyDelta: (state: S, event: E) => S,
): StreamProjectionState<S, E> {
  switch (frame.kind) {
    case "resnapshot_required":
      return resnapshotState(projection.state, frame.reason);
    case "snapshot":
      return applySnapshotFrame(projection, frame.epoch, frame.seq, frame.state, applyDelta);
    case "delta":
      return applyDeltaFrame(projection, frame.epoch, frame.seq, frame.event, applyDelta);
    default:
      return assertNever(frame);
  }
}
