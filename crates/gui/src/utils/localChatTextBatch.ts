import type { LocalChatTextEvent } from "../bindings";

const activeFlushers = new Set<() => void>();

export function flushPendingLocalChatText() {
  for (const flush of activeFlushers) flush();
}

const PUBLICATION_INTERVAL_MS = 32;
const MAX_PENDING_CHARS = 64 * 1024;
const MAX_PENDING_EVENTS = 128;

const identity = (e: LocalChatTextEvent): string =>
  JSON.stringify([e.backend_session_id, e.harness, e.thread_id, e.turn_id, e.item_id, e.parent_tool_use_id, e.is_root]);

export function createLocalChatTextBatch(publish: (event: LocalChatTextEvent) => void) {
  let disposed = false;
  let pending: LocalChatTextEvent[] = [];
  let chars = 0;
  let count = 0;
  let timer: ReturnType<typeof setTimeout> | undefined;

  const flush = () => {
    clearTimeout(timer);
    timer = undefined;
    const batch = pending;
    pending = [];
    chars = 0;
    count = 0;
    for (const event of batch) publish(event);
  };

  activeFlushers.add(flush);

  return {
    flush,
    dispose() {
      disposed = true;
      flush();
      activeFlushers.delete(flush);
    },
    push(event: LocalChatTextEvent) {
      if (disposed) return;
      if (!event.is_partial || !event.item_id) {
        flush();
        publish(event);
        return;
      }
      if (chars + event.text.length > MAX_PENDING_CHARS || count === MAX_PENDING_EVENTS) flush();
      if (event.text.length >= MAX_PENDING_CHARS) {
        publish(event);
        return;
      }
      const last = pending.at(-1);
      if (last && identity(last) === identity(event)) {
        pending[pending.length - 1] = { ...last, text: last.text + event.text };
      } else {
        pending.push({ ...event });
      }
      chars += event.text.length;
      count += 1;
      timer ??= setTimeout(flush, PUBLICATION_INTERVAL_MS);
    },
  };
}
