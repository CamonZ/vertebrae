import { optionalPhase } from "../chat/chatSession";
import { useChatStore } from "../stores/chatStore";
import { isFocusKeepInput } from "./focusKeep";

export interface FocusTraceEntry {
  at: number;
  kind:
    | "focusin"
    | "focusout"
    | "focus-call"
    | "blur-call"
    | "silent-change"
    | "user"
    | "recovered"
    | "loss";
  target: string;
  related?: string | null;
  active?: string | null;
  event?: string | null;
  store?: string | null;
  reason?: string;
  stack?: string;
}

export interface FocusTrace {
  entries(): FocusTraceEntry[];
  losses(): FocusTraceEntry[];
  export(): string;
  clear(): void;
  uninstall(): void;
}

const MAX_ENTRIES = 1000;
const USER_ACTION_WINDOW_MS = 600;
const SILENT_POLL_MS = 200;
const COPY_SHORTCUT = { key: "F", ctrlKey: true, altKey: true, shiftKey: true };
const BADGE_STYLE = {
  position: "fixed",
  left: "8px",
  bottom: "8px",
  zIndex: "2147483647",
  padding: "2px 8px",
  borderRadius: "999px",
  font: "11px/1.6 var(--font-mono, monospace)",
  background: "var(--color-err-wash)",
  color: "var(--color-err)",
  border: "1px solid var(--color-err)",
};

type WindowWithTrace = Window & { __vtbFocusTrace?: FocusTrace; event?: Event };

const captureStack = () => new Error().stack?.split("\n").slice(2, 10).join("\n");
const currentEventType = () => {
  const ev = (window as unknown as { event?: { type?: string } }).event;
  return typeof ev?.type === "string" ? ev.type : null;
};
const isCopyShortcut = (e: KeyboardEvent) =>
  e.key === COPY_SHORTCUT.key && e.ctrlKey && e.altKey && e.shiftKey;
const isMovingKey = (e: KeyboardEvent) =>
  e.key === "Tab" ||
  e.key === "Escape" ||
  e.key === "F6" ||
  e.metaKey ||
  e.ctrlKey ||
  e.altKey ||
  e.key.startsWith("Arrow");

export function describeElement(element: Element | null | undefined): string {
  if (!element) return "null";
  if (element === document.body) return "body";
  const parts = [element.tagName.toLowerCase()];
  const testId = element.getAttribute("data-testid");
  if (testId) parts.push(`[testid=${testId}]`);
  const label = element.getAttribute("aria-label");
  if (label) parts.push(`[aria=${label.slice(0, 40)}]`);
  if (element.id) parts.push(`#${element.id}`);
  const pane = element.closest("[data-pane-id]")?.getAttribute("data-pane-id");
  if (pane) parts.push(`@pane:${pane.slice(0, 8)}`);
  if (!element.isConnected) parts.push("(detached)");
  return parts.join("");
}

/** One composer of a pane took over from another, as when a new chat finishes opening. */
function isHandover(from: Element, to: Element | null): boolean {
  const paneOf = (element: Element) => element.closest("[data-pane-id]")?.getAttribute("data-pane-id");
  return isFocusKeepInput(to) && !from.isConnected && !!paneOf(from) && paneOf(from) === paneOf(to);
}

function describeStoreChange(
  previous: ReturnType<typeof useChatStore.getState>,
  next: ReturnType<typeof useChatStore.getState>
): string {
  const keys = (Object.keys(next) as (keyof typeof next)[]).filter(
    (k) => typeof next[k] !== "function" && next[k] !== previous[k]
  );
  const sessions =
    next.sessions !== previous.sessions
      ? Object.keys(next.sessions)
          .filter((id) => next.sessions[id] !== previous.sessions[id])
          .slice(0, 4)
          .map((id) => `${id.slice(0, 8)}:${optionalPhase(next.sessions[id])?.kind ?? "gone"}`)
      : [];
  return `${keys.join(",")}${sessions.length ? ` sessions=${sessions.join(" ")}` : ""}`;
}

export function installFocusTrace(): FocusTrace {
  const win = window as WindowWithTrace;
  win.__vtbFocusTrace?.uninstall();
  const entries: FocusTraceEntry[] = [];
  let lastUserAction = { at: -Infinity, what: "" };
  let lastStore: { at: number; summary: string } | null = null;
  let lastActive: Element | null = document.activeElement;
  let focusEventSinceCheck = false;
  let badge: HTMLButtonElement | null = null;

  const record = (entry: Omit<FocusTraceEntry, "at">) => {
    const full = { at: Math.round(performance.now()), ...entry };
    entries.push(full);
    if (entries.length > MAX_ENTRIES) entries.splice(0, entries.length - MAX_ENTRIES);
    return full;
  };
  const storeNote = () =>
    lastStore && performance.now() - lastStore.at < 1000
      ? `${String(Math.round(performance.now() - lastStore.at))}ms ago: ${lastStore.summary}`
      : null;
  const userActed = () => performance.now() - lastUserAction.at < USER_ACTION_WINDOW_MS;
  const losses = () => entries.filter((e) => e.kind === "loss");
  const exportTrace = () => JSON.stringify({ exportedAt: new Date().toISOString(), entries }, null, 2);

  const copy = async () => {
    try {
      await navigator.clipboard.writeText(exportTrace());
      console.info("[FOCUS_TRACE] copied", entries.length, "entries");
    } catch (error) {
      console.warn("[FOCUS_TRACE] copy failed", error);
    }
  };

  const showBadge = () => {
    if (!badge) {
      badge = document.createElement("button");
      badge.type = "button";
      badge.setAttribute("data-testid", "focus-trace-badge");
      badge.title = "Unexplained focus losses (dev). Click or ⌃⌥⇧F to copy the trace.";
      Object.assign(badge.style, BADGE_STYLE);
      badge.addEventListener("mousedown", (e) => {
        e.preventDefault();
      });
      badge.addEventListener("click", () => void copy());
      document.body.append(badge);
    }
    badge.textContent = `focus lost ×${String(losses().length)}`;
  };

  const reportLoss = (input: Element, reason: string, active: Element | null) => {
    const recent = entries
      .filter((e) => e.kind === "focus-call" || e.kind === "blur-call")
      .slice(-1)
      .find((e) => performance.now() - e.at < 100);
    const loss = record({
      kind: "loss",
      target: describeElement(input),
      active: describeElement(active),
      reason,
      store: storeNote(),
      ...(recent?.stack ? { stack: recent.stack } : {}),
    });
    console.warn("[FOCUS_TRACE] focus lost", loss);
    showBadge();
  };

  const onUser = (event: Event) => {
    if (event instanceof KeyboardEvent) {
      if (isCopyShortcut(event)) {
        event.preventDefault();
        void copy();
        return;
      }
      if (!isMovingKey(event)) return;
      lastUserAction = { at: performance.now(), what: `key:${event.key}` };
    } else {
      lastUserAction = { at: performance.now(), what: event.type };
    }
    record({ kind: "user", target: describeElement(event.target as Element), event: lastUserAction.what });
  };

  const onFocusIn = (event: FocusEvent) => {
    focusEventSinceCheck = true;
    lastActive = event.target as Element;
    record({
      kind: "focusin",
      target: describeElement(event.target as Element),
      related: describeElement(event.relatedTarget as Element | null),
    });
  };

  const onFocusOut = (event: FocusEvent) => {
    focusEventSinceCheck = true;
    const target = event.target as Element;
    record({
      kind: "focusout",
      target: describeElement(target),
      related: describeElement(event.relatedTarget as Element | null),
      store: storeNote(),
    });
    if (!isFocusKeepInput(target)) return;
    const explained = userActed();
    const causeOf = () =>
      !target.isConnected
        ? "removed"
        : target.disabled
          ? "disabled"
          : event.relatedTarget
            ? "moved-programmatically"
            : "blurred";
    setTimeout(() => {
      lastActive = document.activeElement;
      if (lastActive === target || !document.hasFocus() || explained) return;
      const cause = causeOf();
      setTimeout(() => {
        if (document.activeElement === target || isHandover(target, document.activeElement)) {
          record({ kind: "recovered", target: describeElement(target), reason: cause });
        } else {
          reportLoss(target, cause, document.activeElement);
        }
      }, 100);
    }, 0);
  };

  const originalFocus = Object.getOwnPropertyDescriptor(HTMLElement.prototype, "focus")
    ?.value as typeof HTMLElement.prototype.focus;
  const originalBlur = Object.getOwnPropertyDescriptor(HTMLElement.prototype, "blur")
    ?.value as typeof HTMLElement.prototype.blur;
  HTMLElement.prototype.focus = function tracedFocus(this: HTMLElement, options?: FocusOptions) {
    const from = document.activeElement;
    if (from !== this) {
      const stack = captureStack();
      record({
        kind: "focus-call",
        target: describeElement(this),
        active: describeElement(from),
        event: currentEventType(),
        store: storeNote(),
        ...(stack ? { stack } : {}),
      });
    }
    originalFocus.call(this, options);
  };
  HTMLElement.prototype.blur = function tracedBlur(this: HTMLElement) {
    const stack = captureStack();
    record({
      kind: "blur-call",
      target: describeElement(this),
      event: currentEventType(),
      ...(stack ? { stack } : {}),
    });
    originalBlur.call(this);
  };

  const poll = window.setInterval(() => {
    const active = document.activeElement;
    const previous = lastActive;
    const sawEvent = focusEventSinceCheck;
    focusEventSinceCheck = false;
    lastActive = active;
    if (active === previous || sawEvent) return;
    record({ kind: "silent-change", target: describeElement(previous), active: describeElement(active), store: storeNote() });
    if (isFocusKeepInput(previous) && !userActed() && document.hasFocus()) {
      const reason = !previous.isConnected
        ? "removed-silently"
        : previous.disabled
          ? "disabled-silently"
          : "unrendered-silently";
      reportLoss(previous, reason, active);
    }
  }, SILENT_POLL_MS);

  const unsubscribeStore = useChatStore.subscribe((next, previous) => {
    lastStore = { at: performance.now(), summary: describeStoreChange(previous, next) };
  });

  window.addEventListener("pointerdown", onUser, true);
  window.addEventListener("keydown", onUser, true);
  document.addEventListener("focusin", onFocusIn, true);
  document.addEventListener("focusout", onFocusOut, true);

  const trace: FocusTrace = {
    entries: () => [...entries],
    losses,
    export: exportTrace,
    clear: () => {
      entries.length = 0;
      badge?.remove();
      badge = null;
    },
    uninstall: () => {
      window.clearInterval(poll);
      unsubscribeStore();
      window.removeEventListener("pointerdown", onUser, true);
      window.removeEventListener("keydown", onUser, true);
      document.removeEventListener("focusin", onFocusIn, true);
      document.removeEventListener("focusout", onFocusOut, true);
      HTMLElement.prototype.focus = originalFocus;
      HTMLElement.prototype.blur = originalBlur;
      badge?.remove();
      badge = null;
    },
  };
  win.__vtbFocusTrace = trace;
  return trace;
}
