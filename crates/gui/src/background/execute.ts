import type { ReplayContext } from "../chat/replay";
import type { ChatMessage } from "../chat/chatSession";
import { dataWeight, FRAGMENT_CHARS, MAX_JOB_BYTES } from "./budget";
import type { BackgroundResult, BackgroundTask } from "./types";

export function createReplayBuffer() {
  let lines: string[] = [];
  let previous: string[] = [];
  let projected: ChatMessage[] = [];
  let offset = 0;
  let partial = "";
  let encoded = "";

  function readFragment() {
    const fragment = encoded.slice(0, FRAGMENT_CHARS);
    encoded = encoded.slice(fragment.length);

    return { fragment, continued: encoded.length > 0 };
  }

  return {
    append(batch: string[], continued: boolean) {
      for (const line of batch) {
        lines.push(partial + line);
        partial = "";
      }

      if (continued) partial = lines.pop() ?? "";
      return lines.length;
    },

    async project(context: ReplayContext) {
      const { replayLinesToChatMessages } = await import("../chat/replay");
      const { replaySpeedTier } = await import("../utils/localChatSpeedTier");

      previous = lines.concat(previous);
      lines = [];
      projected = replayLinesToChatMessages(previous, context);
      const recoveredSpeedTier = replaySpeedTier(previous, context.providerResumeId);
      offset = 0;

      return { count: projected.length, recoveredSpeedTier };
    },

    read() {
      if (encoded) return readFragment();

      const start = offset;
      let remaining = MAX_JOB_BYTES;

      while (offset < projected.length) {
        remaining -= dataWeight(projected[offset], remaining);
        if (remaining < 0) {
          if (offset > start) break;

          encoded = JSON.stringify(projected[offset++]);
          return readFragment();
        }

        offset++;
      }

      const batch = projected.slice(start, offset);
      if (offset === projected.length) projected = [];

      return batch;
    },
  };
}

/** The worker reuses the canonical parsers; no provider or renderer protocol is reimplemented. */
export async function executeBackgroundTask(
  task: BackgroundTask,
  buffer = createReplayBuffer()
): Promise<BackgroundResult> {
  switch (task.kind) {
    case "append":
      return { kind: task.kind, value: buffer.append(task.lines, task.continued) };
    case "project":
      return { kind: task.kind, value: await buffer.project(task.context) };
    case "read":
      return { kind: task.kind, value: buffer.read() };
    case "patch": {
      const { preparePatches } =
        await import("../components/thread/toolChange/preparePatches");

      return { kind: task.kind, value: preparePatches(task) };
    }

    case "tool_chain": {
      const { buildToolChain } =
        await import("../components/thread/toolChange/diffComments");

      return { kind: task.kind, value: buildToolChain(task.annotations) };
    }

    case "replay": {
      const { prepareProviderReplay } =
        await import("../chat/replay");

      return { kind: task.kind, value: prepareProviderReplay(task.input) };
    }
  }
}
