import type { BackgroundWorkStatus, BackgroundWorkUpdate } from "./backgroundWork";
export const STATUSES: BackgroundWorkStatus[] = ["running", "completed", "failed", "cancelled", "unknown"];

export const OBSERVED_AT = "2026-11-13T00:00:00Z";

export interface Step {
  id: string;
  eventId: string;
  generation: number;
  status: BackgroundWorkStatus;
  live: boolean;
  turn: string | null;
  progress: string | null;
}

export function update(step: Omit<Step, "live">): BackgroundWorkUpdate {
  return {
    eventId: step.eventId,
    workId: step.id,
    generation: step.generation,
    kind: "command",
    providerKind: null,
    status: step.status,
    description: null,
    progress: step.progress,
    launchToolId: null,
    startedAt: null,
    finishedAt: null,
    error: null,
    observedAt: OBSERVED_AT,
    turnId: step.turn,
    threadId: null,
  };
}
