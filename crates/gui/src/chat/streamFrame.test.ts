import { describe, expect, it } from "vitest";
import {
  createStreamProjection,
  reduceStreamFrame,
  type StreamFrame,
} from "./streamFrame";

describe("streamFrame", () => {
  const apply = (state: string[], event: string) => [...state, event];

  it("buffers deltas during snapshot transfer, deduplicates, and drains in order", () => {
    let proj = createStreamProjection<string[], string>();
    proj = reduceStreamFrame(
      proj,
      { kind: "delta", epoch: 1, seq: 2, event: "e2" },
      apply,
    );
    proj = reduceStreamFrame(
      proj,
      { kind: "delta", epoch: 1, seq: 3, event: "e3" },
      apply,
    );
    expect(proj.bufferedDeltas).toHaveLength(2);

    proj = reduceStreamFrame(
      proj,
      { kind: "snapshot", epoch: 1, seq: 2, state: ["e1", "e2"] },
      apply,
    );
    expect(proj.cursor).toEqual({ epoch: 1, seq: 3, snapshotApplied: true });
    expect(proj.state).toEqual(["e1", "e2", "e3"]);
    expect(proj.resnapshotReason).toBeNull();
  });

  it("triggers resnapshot on buffer_overflow, epoch_changed, and cursor_expired", () => {
    let proj = createStreamProjection<string[], string>();
    proj = reduceStreamFrame(
      proj,
      { kind: "snapshot", epoch: 1, seq: 5, state: ["s5"] },
      apply,
    );

    const gapFrame: StreamFrame<string[], string> = {
      kind: "delta",
      epoch: 1,
      seq: 7,
      event: "e7",
    };
    expect(reduceStreamFrame(proj, gapFrame, apply).resnapshotReason).toBe(
      "cursor_expired",
    );

    const epochFrame: StreamFrame<string[], string> = {
      kind: "delta",
      epoch: 2,
      seq: 1,
      event: "e1",
    };
    expect(reduceStreamFrame(proj, epochFrame, apply).resnapshotReason).toBe(
      "epoch_changed",
    );

    const overflowFrame: StreamFrame<string[], string> = {
      kind: "resnapshot_required",
      reason: "buffer_overflow",
    };
    expect(reduceStreamFrame(proj, overflowFrame, apply).resnapshotReason).toBe(
      "buffer_overflow",
    );
  });
});
