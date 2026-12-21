import { mergeProjectedReplay, type ReplayPreparation } from "../chat/replay";
import type { ChatMessage } from "../chat/chatSession";
import { FRAGMENT_CHARS, MAX_JOB_BYTES } from "./budget";
import { createBackgroundClient, spawnWorker } from "./client";

function* batches(lines: string[]) {
  let remaining = MAX_JOB_BYTES - 512;
  let batch: string[] = [];

  for (const line of lines) {
    const bytes = line.length * 2 + 64;

    if (bytes > remaining && batch.length) {
      yield { lines: batch, continued: false };
      remaining = MAX_JOB_BYTES - 512;
      batch = [];
    }

    if (bytes > remaining) {
      for (let start = 0; start < line.length; start += FRAGMENT_CHARS) {
        const end = start + FRAGMENT_CHARS;
        yield { lines: [line.slice(start, end)], continued: end < line.length };
      }
    } else {
      batch.push(line);
      remaining -= bytes;
    }
  }

  if (batch.length) yield { lines: batch, continued: false };
}

async function readMessages(client: ReturnType<typeof createBackgroundClient>, count: number, signal: AbortSignal) {
  const projected: ChatMessage[] = [];
  let partial = "";

  while (projected.length < count) {
    const batch = await client.run({ kind: "read" }, signal);

    if ("fragment" in batch) {
      partial += batch.fragment;
      if (!batch.continued) {
        projected.push(JSON.parse(partial) as ChatMessage);
        partial = "";
      }
      continue;
    }

    if (!batch.length) throw new Error("Conversation history was interrupted.");
    for (const message of batch) projected.push(message);
  }

  return projected;
}

const warmWorkers = new WeakMap<string[], ReturnType<typeof createBackgroundClient>>();

function acquireWorker(lines: string[], previous?: string[]) {
  if (previous) {
    const client = warmWorkers.get(previous);
    warmWorkers.delete(previous);

    if (client?.hasWorker) {
      return { client, pending: lines.slice(0, lines.length - previous.length) };
    }
  }

  return { client: createBackgroundClient(spawnWorker, { timeoutMs: null }), pending: lines };
}

export async function projectLargeReplay(
  plan: ReplayPreparation,
  signal: AbortSignal,
  previous?: string[],
  hasMore = false
) {
  const { client, pending } = acquireWorker(plan.lines, previous);

  try {
    for (const batch of batches(pending)) {
      await client.run({ kind: "append", ...batch }, signal);
    }

    const { count, recoveredSpeedTier } = await client.run({ kind: "project", context: plan.context }, signal);
    const projected = await readMessages(client, count, signal);
    const merged = mergeProjectedReplay(projected, plan);

    if (hasMore) warmWorkers.set(plan.lines, client);
    else client.dispose();

    return {
      projected,
      recoveredSpeedTier: plan.recoveredSpeedTier ?? recoveredSpeedTier,
      ...merged,
    };
  } catch (error) {
    client.dispose();
    throw error;
  }
}
