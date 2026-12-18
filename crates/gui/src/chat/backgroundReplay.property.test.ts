import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { expect, test, vi } from "vitest";
import { required } from "../test/required";
import type { BackgroundWorkConversationEvent } from "../types/conversation";
import { OBSERVED_AT, STATUSES, update } from "./backgroundFixture";
import {
  activeBackgroundWorkCount,
  EMPTY_BACKGROUND_WORK,
  foldBackgroundEvent,
  type BackgroundWorkState,
  type BackgroundWorkStatus,
} from "./backgroundWork";

vi.mock("../bindings", () => ({ commands: {}, events: {} }));

function replayEvent(
  id: string,
  eventId: string,
  generation: number,
  status: BackgroundWorkStatus,
  progress: string | null
): BackgroundWorkConversationEvent {
  return {
    kind: "background_work",
    timestamp: OBSERVED_AT,
    update: update({ id, eventId, generation, status, progress, turn: null }),
  };
}

function fold(events: BackgroundWorkConversationEvent[], live: boolean) {
  let state = EMPTY_BACKGROUND_WORK;
  const outcomes: string[] = [];

  for (const event of events) {
    const result = foldBackgroundEvent(state, event, { live });

    state = result.state;
    outcomes.push(
      ...result.transitions.map((record) => `${record.workId}#${String(record.generation)}:${record.status}`)
    );
  }

  return { state, outcomes };
}

function lifecycle(state: BackgroundWorkState) {
  return Object.fromEntries(
    Object.values(state.records).map((record) => [
      record.workId,
      [record.generation, record.status, record.progress, record.originTurnId],
    ])
  );
}

function drawHistory(tc: hegel.TestCase, id: string) {
  const events: BackgroundWorkConversationEvent[] = [];
  const length = tc.draw(gs.integers({ minValue: 1, maxValue: 6 }));
  let generation = 0;

  for (let index = 0; index < length; index++) {
    const status = tc.draw(gs.sampledFrom(STATUSES));
    const progress = tc.draw(gs.booleans()) ? `${id}-p${String(index)}` : null;

    events.push(replayEvent(id, `${id}-${String(index)}`, generation, status, progress));

    // Only live evidence revives work that ended without an outcome, so a
    // provider that runs it again does so as a new generation.
    if (status === "unknown" || (status !== "running" && tc.draw(gs.booleans()))) {
      generation += 1;
    }
  }

  return events;
}

function interleave(tc: hegel.TestCase, histories: BackgroundWorkConversationEvent[][]) {
  const open = histories.map((history) => [...history]).filter((history) => history.length);
  const interleaved: BackgroundWorkConversationEvent[] = [];
  while (open.length) {
    const pick = tc.draw(gs.integers({ minValue: 0, maxValue: open.length - 1 }));
    const history = required(open[pick]);
    interleaved.push(required(history.shift()));
    if (!history.length) open.splice(pick, 1);
  }
  return interleaved;
}

test("live, full replay and paged replay agree; duplicates and interleaving of independent work are invisible", () => {
  hegel.test(
    (tc) => {
      const histories = ["a", "b", "c"].map((id) => drawHistory(tc, id));
      const ordered = histories.flat();
      const interleaved = interleave(tc, histories);
      const duplicated = interleaved.flatMap((event) => (tc.draw(gs.booleans()) ? [event, event] : [event]));
      const boundary = tc.draw(gs.integers({ minValue: 0, maxValue: interleaved.length }));

      const live = fold(ordered, true);
      const replay = fold(ordered, false);
      const permuted = fold(duplicated, false);
      const pagedOlder = fold(interleaved.slice(0, boundary), false);
      const pagedFull = fold(interleaved, false);

      expect(lifecycle(replay.state)).toEqual(lifecycle(live.state));
      expect(lifecycle(permuted.state)).toEqual(lifecycle(replay.state));
      expect(lifecycle(pagedFull.state)).toEqual(lifecycle(replay.state));

      expect(replay.outcomes).toEqual(live.outcomes);
      expect([...permuted.outcomes].sort()).toEqual([...replay.outcomes].sort());
      for (const outcome of pagedOlder.outcomes) {
        expect(pagedFull.outcomes).toContain(outcome);
      }

      expect(activeBackgroundWorkCount(replay.state)).toBe(0);
    },
    { testCases: 300 }
  );
});
