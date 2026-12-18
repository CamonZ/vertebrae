import { required } from "../test/required";
import { OBSERVED_AT, STATUSES, update, type Step } from "./backgroundFixture";
/**
 * The reference model is written from the contract, not from the reducer:
 * every status has a rank (running < unknown < definitive outcome) and the
 * model decides each transition by rank alone.
 */
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { expect, test, vi } from "vitest";
import { useChatStore, type ChatSession } from "../stores/chatStore";
import {
  activeBackgroundWorkCount,
  applyBackgroundRoster,
  applyBackgroundUpdate,
  EMPTY_BACKGROUND_WORK,
  markBackgroundWorkStale,
  type BackgroundWorkState,
  type BackgroundWorkStatus,
} from "./backgroundWork";

vi.mock("../bindings", () => ({ commands: {}, events: {} }));

const rank = (status: BackgroundWorkStatus) => (status === "running" ? 0 : status === "unknown" ? 1 : 2);

interface ModelRecord {
  generation: number;
  status: BackgroundWorkStatus;
  liveRunning: boolean;
  roster: boolean;
  originTurn: string | null;
  progress: string | null;
}

class Model {
  records = new Map<string, ModelRecord>();
  seen = new Set<string>();

  update(step: Step) {
    if (this.seen.has(step.eventId)) return;

    this.seen.add(step.eventId);
    this.apply(step);
  }

  roster(eventId: string, listed: Set<string>, live: boolean) {
    if (this.seen.has(eventId)) return;

    this.seen.add(eventId);

    for (const [id, record] of this.records) {
      if (record.roster && record.status === "running" && !listed.has(id)) {
        record.status = "unknown";
        record.liveRunning = false;
      }
    }

    for (const id of listed) {
      const generation = this.records.get(id)?.generation ?? 0;

      this.apply({ id, eventId, generation, status: "running", live, turn: null, progress: null });
      const record = this.records.get(id);
      if (!record) throw new Error("Missing roster entry " + id);
      record.roster = true;
    }
  }

  disconnect() {
    for (const record of this.records.values()) record.liveRunning = false;
  }

  check(state: BackgroundWorkState) {
    const actual = Object.fromEntries(
      Object.values(state.records).map((record) => [
        record.workId,
        {
          generation: record.generation,
          status: record.status,
          liveRunning: record.fresh,
          roster: record.rosterTracked,
          originTurn: record.originTurnId,
          progress: record.progress,
        },
      ])
    );
    const active = [...this.records.values()].filter(
      (record) => record.status === "running" && record.liveRunning
    ).length;

    expect(actual).toEqual(Object.fromEntries(this.records));
    expect(activeBackgroundWorkCount(state)).toBe(active);
  }

  private apply({ id, generation, status, live, turn, progress }: Step) {
    const created: ModelRecord = {
      generation,
      status,
      liveRunning: live && status === "running",
      roster: false,
      originTurn: turn,
      progress,
    };
    const current = this.records.get(id);

    if (!current) {
      this.records.set(id, created);
      return;
    }

    if (generation < current.generation) return;

    if (generation > current.generation) {
      this.records.set(id, { ...created, originTurn: current.originTurn ?? turn });
      return;
    }

    if (!this.admits(rank(current.status), rank(status), live)) return;

    current.status = status;
    if (progress !== null) current.progress = progress;
    current.liveRunning = status === "running" && (current.liveRunning || live);
  }

  private admits(from: number, to: number, live: boolean) {
    if (from === 2) return to === 2;
    if (from === 1 && to === 0) return live;
    return true;
  }
}

function drawStep(tc: hegel.TestCase, eventId: string): Step {
  const id = `w${String(tc.draw(gs.integers({ minValue: 0, maxValue: 2 })))}`;
  const generation = tc.draw(gs.integers({ minValue: 0, maxValue: 2 }));
  const status = tc.draw(gs.sampledFrom(STATUSES));
  const live = tc.draw(gs.booleans());
  const turn = tc.draw(gs.booleans()) ? `t${String(tc.draw(gs.integers({ minValue: 0, maxValue: 2 })))}` : null;
  const progress = tc.draw(gs.booleans()) ? `p${String(tc.draw(gs.integers({ minValue: 0, maxValue: 3 })))}` : null;

  return { id, eventId, generation, status, live, turn, progress };
}

test("projection agrees with the reference model after every operation", () => {
  hegel.test(
    (tc) => {
      const model = new Model();
      let state = EMPTY_BACKGROUND_WORK;
      const delivered: Array<() => void> = [];
      const steps = tc.draw(gs.integers({ minValue: 0, maxValue: 40 }));

      for (let index = 0; index < steps; index++) {
        const choice = tc.draw(gs.integers({ minValue: 0, maxValue: 9 }));
        const eventId = `e${String(index)}`;

        if (choice <= 5) {
          const step = drawStep(tc, eventId);
          tc.note(`update ${JSON.stringify(step)}`);

          const run = () => {
            state = applyBackgroundUpdate(state, update(step), { live: step.live }).state;
            model.update(step);
          };

          run();
          delivered.push(run);
        } else if (choice <= 7) {
          const listed = new Set(["w0", "w1", "w2"].filter(() => tc.draw(gs.booleans())));
          const live = tc.draw(gs.booleans());
          tc.note(`roster [${[...listed].join(",")}] live=${String(live)}`);

          const run = () => {
            const roster = {
              eventId,
              observedAt: OBSERVED_AT,
              turnId: null,
              work: [...listed].map((workId) => ({
                workId,
                kind: "command" as const,
                providerKind: null,
                description: null,
              })),
            };

            state = applyBackgroundRoster(state, roster, { live }).state;
            model.roster(eventId, listed, live);
          };

          run();
          delivered.push(run);
        } else if (choice === 8) {
          tc.note("disconnect");

          state = markBackgroundWorkStale(state);
          model.disconnect();
        } else if (delivered.length > 0) {
          const redelivered = tc.draw(gs.integers({ minValue: 0, maxValue: delivered.length - 1 }));
          tc.note(`redeliver #${String(redelivered)}`);

          required(delivered[redelivered])();
        }

        model.check(state);
      }
    },
    { testCases: 300 }
  );
});

test("foreground lifecycle changes keep background work isolated by session", () => {
  const ids = ["a", "b"] as const;
  const session = (id: string): ChatSession => ({
    id,
    label: id,
    projectPath: "/" + id,
    messages: [],
    status: "open",
    harness: "claude",
    backendSessionId: "backend-" + id,
    providerResumeId: null,
  });
  const actions = useChatStore.getState();

  hegel.test(
    (tc) => {
      useChatStore.setState({
        ...useChatStore.getInitialState(),
        sessions: { a: session("a"), b: session("b") },
        activeSessionId: "a",
      });
      const models = { a: new Model(), b: new Model() };
      const steps = tc.draw(gs.integers({ minValue: 1, maxValue: 30 }));
      for (let n = 0; n < steps; n++) {
        const target = tc.draw(gs.sampledFrom(ids));
        if (tc.draw(gs.integers({ minValue: 0, maxValue: 3 })) === 0) {
          actions.setSessionLifecycle(target, tc.draw(gs.sampledFrom(["streaming", "idle", "error"] as const)));
        } else {
          const step = { ...drawStep(tc, String(n)), live: true };
          actions.applyBackgroundWork(target, update(step));
          models[target].update(step);
        }

        const sessions: Partial<Record<string, ChatSession>> = useChatStore.getState().sessions;
        for (const id of ids) {
          const stored = sessions[id];
          if (!stored) throw new Error("Missing chat " + id);
          models[id].check(stored.backgroundWork ?? EMPTY_BACKGROUND_WORK);
          const outcomes = stored.messages.filter((message) => message.kind === "background_outcome");
          expect(outcomes.length).toBeLessThanOrEqual(models[id].seen.size);
        }
      }
    },
    { testCases: 150 }
  );
});
