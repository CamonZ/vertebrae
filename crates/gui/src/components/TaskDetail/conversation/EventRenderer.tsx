import { createContext, useContext, useState, type ReactNode } from "react";
import type {
  AssistantMessageEvent,
  ConversationEvent,
  FileEditEvent,
  ThinkingEvent,
  TodoListEvent,
  ToolCallEvent,
  ToolResultEvent,
} from "../../../types/conversation";
import { MarkdownContent } from "../../shared/MarkdownContent";
import { ToolCallBlock } from "../../molecules/ToolCallBlock";
import { EventGlyph } from "./EventGlyph";
import { levelTintClass } from "./levelColors";

export type TimeMode = "absolute" | "differential";

export const TimeModeContext = createContext<{ mode: TimeMode; toggle: () => void }>({
  mode: "absolute",
  toggle: () => {},
});

export function humanizeStepName(name: string | null | undefined): string {
  return name ? name.replace(/_/g, " ") : "step";
}

export function formatDurationShort(ms: number): string {
  if (ms < 1000) return `${String(ms)}ms`;
  if (ms < 60000) return `${(ms / 1000).toFixed(1)}s`;
  return `${String(Math.floor(ms / 60000))}m ${String(Math.round((ms % 60000) / 1000))}s`;
}

export function formatTimeWithMs(isoString: string): string {
  try {
    const date = new Date(isoString);
    const time = date.toLocaleTimeString("en-US", { hour: "2-digit", minute: "2-digit", second: "2-digit", hour12: false });
    return `${time}.${date.getMilliseconds().toString().padStart(3, "0")}`;
  } catch {
    return isoString.slice(11, 23);
  }
}

export function formatDifferential(currentTs: string, previousTs: string | null): string {
  if (!previousTs) return "—";
  try {
    const diffMs = Math.abs(new Date(currentTs).getTime() - new Date(previousTs).getTime());
    if (diffMs < 1000) return `${String(diffMs)}ms after`;
    if (diffMs < 60000) return `${(diffMs / 1000).toFixed(1)}s after`;
    if (diffMs < 3600000) return `${String(Math.floor(diffMs / 60000))}m ${String(Math.round((diffMs % 60000) / 1000))}s after`;
    return `${String(Math.floor(diffMs / 3600000))}h ${String(Math.round((diffMs % 3600000) / 60000))}m after`;
  } catch {
    return "? after";
  }
}

export function Timestamp({ timestamp, previousTimestamp }: { timestamp: string; previousTimestamp: string | null }) {
  const { mode, toggle } = useContext(TimeModeContext);
  const displayTime = mode === "absolute" ? formatTimeWithMs(timestamp) : formatDifferential(timestamp, previousTimestamp);

  return (
    <span
      role="button"
      tabIndex={0}
      onClick={(e) => { e.stopPropagation(); toggle(); }}
      onKeyDown={(e) => { if (e.key === "Enter" || e.key === " ") { e.stopPropagation(); toggle(); } }}
      className="text-secondary text-fg-mute hover:text-accent font-mono cursor-pointer flex-shrink-0 transition-colors"
      title={mode === "absolute" ? "Click for differential time" : "Click for absolute time"}
    >
      {displayTime}
    </span>
  );
}

export function ThinkingBlock({ event, previousTimestamp, level = null }: { event: ThinkingEvent; previousTimestamp: string | null; level?: string | null }) {
  return (
    <div className="py-2">
      <div className="flex items-start gap-2">
        <EventGlyph event={event} tintClassName={levelTintClass(level)} className="mt-1" />
        <div className="flex-1 min-w-0"><MarkdownContent text={event.text} /></div>
        <Timestamp timestamp={event.timestamp} previousTimestamp={previousTimestamp} />
      </div>
    </div>
  );
}

export function ToolCall({ event }: { event: ToolCallEvent; previousTimestamp: string | null }) {
  return <ToolCallBlock toolName={event.displayName} summary={event.summary} state="pending" input={JSON.stringify(event.input, null, 2)} />;
}

export function AssistantMessageBlock({ event, previousTimestamp }: { event: AssistantMessageEvent; previousTimestamp: string | null }) {
  return (
    <div data-testid="assistant-message" className="py-2 border-l-2 border-accent/40 pl-3">
      <div className="flex items-start gap-2">
        <span className="t-label text-accent mt-1">assistant</span>
        <div className="flex-1 min-w-0"><MarkdownContent text={event.text} /></div>
        <Timestamp timestamp={event.timestamp} previousTimestamp={previousTimestamp} />
      </div>
    </div>
  );
}

const CHANGE_KIND_CLASS: Record<string, string> = {
  add: "text-ok",
  delete: "text-err",
  update: "text-warn",
  rename: "text-info",
};

function renderDiffLines(diff: string): ReactNode {
  return diff.split("\n").map((line, i) => {
    const cls =
      line.startsWith("+++") || line.startsWith("---")
        ? "text-fg-mute"
        : line.startsWith("@@")
          ? "text-info"
          : line.startsWith("+")
            ? "text-ok"
            : line.startsWith("-")
              ? "text-err"
              : "text-fg-soft";
    return <div key={i} className={cls}>{line || " "}</div>;
  });
}

export function FileEditBlock({ event, previousTimestamp }: { event: FileEditEvent; previousTimestamp: string | null }) {
  const [openIdx, setOpenIdx] = useState<number | null>(null);
  const status = event.status.toLowerCase();
  const failed = ["failed", "declined", "cancelled", "canceled"].includes(status);
  const pending = ["started", "running", "inprogress", "in_progress"].includes(status);

  return (
    <div data-testid="file-edit" data-status={event.status} className="py-2">
      <div className="flex items-start gap-2">
        <span className={`t-label mt-1 ${failed ? "text-err" : pending ? "text-warn" : "text-ok"}`}>
          {failed ? "patch failed" : pending ? "patching" : "patch"}
        </span>
        <div className="flex-1 min-w-0">
          {event.changes.map((change, idx) => {
            const isOpen = openIdx === idx;
            const diff = typeof change.diff === "string" && change.diff.length > 0 ? change.diff : null;
            return (
              <div key={`${change.path}-${String(idx)}`} className="text-content">
                <button type="button" className="flex items-center gap-2 w-full text-left py-0.5" onClick={() => { setOpenIdx(isOpen ? null : idx); }} disabled={!diff}>
                  <span className={`t-label ${CHANGE_KIND_CLASS[change.kind] ?? "text-fg-mute"}`}>{change.kind}</span>
                  <span className="font-mono text-secondary text-fg truncate">{change.path}</span>
                  {diff && (
                    <span className={`text-fg-mute transition-transform ${isOpen ? "rotate-90" : ""}`}>
                      <svg className="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24" aria-hidden="true">
                        <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M9 5l7 7-7 7" />
                      </svg>
                    </span>
                  )}
                </button>
                {isOpen && diff && (
                  <pre className="mt-1 ml-4 p-2 bg-bg-2 rounded-[var(--radius-md)] text-secondary font-mono whitespace-pre-wrap break-words">
                    {renderDiffLines(diff)}
                  </pre>
                )}
              </div>
            );
          })}
        </div>
        <Timestamp timestamp={event.timestamp} previousTimestamp={previousTimestamp} />
      </div>
    </div>
  );
}

export function TodoListBlock({ event, previousTimestamp }: { event: TodoListEvent; previousTimestamp: string | null }) {
  return (
    <div data-testid="todo-list" data-item-id={event.itemId} className="py-2">
      <div className="flex items-start gap-2">
        <span className="t-label text-accent mt-1">plan</span>
        <ul className="flex-1 min-w-0 space-y-0.5">
          {event.items.map((row, i) => (
            <li key={`${String(i)}-${row.text}`} className="flex items-start gap-2 text-content" data-completed={row.completed}>
              <span className={`mt-0.5 flex-shrink-0 ${row.completed ? "text-ok" : "text-fg-mute"}`} aria-hidden="true">
                {row.completed ? "[x]" : "[ ]"}
              </span>
              <span className={row.completed ? "text-fg-mute line-through" : "text-fg"}>{row.text}</span>
            </li>
          ))}
        </ul>
        <Timestamp timestamp={event.timestamp} previousTimestamp={previousTimestamp} />
      </div>
    </div>
  );
}

export function ToolResult({ event }: { event: ToolResultEvent }) {
  return (
    <div className="py-1 ml-8 flex items-start gap-2">
      <EventGlyph event={event} tintClassName={event.isError ? "text-err" : "text-ok"} className="mt-0.5" />
      <span className={`text-secondary whitespace-pre-wrap break-words ${event.isError ? "text-err" : "text-fg-mute"}`}>
        {event.result}
      </span>
    </div>
  );
}

export function EventRenderer({ event, previousTimestamp, level = null }: { event: ConversationEvent; previousTimestamp: string | null; level?: string | null }) {
  if (event.kind === "thinking") return <ThinkingBlock event={event} previousTimestamp={previousTimestamp} level={level} />;
  if (event.kind === "assistant_message") return <AssistantMessageBlock event={event} previousTimestamp={previousTimestamp} />;
  if (event.kind === "tool_call") return <ToolCall event={event} previousTimestamp={previousTimestamp} />;
  if (event.kind === "tool_result") return <ToolResult event={event} />;
  if (event.kind === "file_edit") return <FileEditBlock event={event} previousTimestamp={previousTimestamp} />;
  if (event.kind === "todo_list") return <TodoListBlock event={event} previousTimestamp={previousTimestamp} />;
  return null;
}
