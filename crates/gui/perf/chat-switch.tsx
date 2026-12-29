import { QueryClientProvider } from "@tanstack/react-query";
import { mockIPC } from "@tauri-apps/api/mocks";
import { Profiler } from "react";
import { createRoot } from "react-dom/client";
import { MemoryRouter } from "react-router-dom";
import { ChatWindowManager } from "../src/components/ChatWindow/ChatWindowManager";
import { TitleBarChatTabs } from "../src/components/ChatWindow/TitleBarChatTabs";
import { queryClient } from "../src/query/queryClient";
import {
  useChatStore,
  type ChatMessage,
  type ChatSession,
} from "../src/stores/chatStore";
import { initializeProjectScope } from "../src/stores/projectSelection";
import { useUIStore } from "../src/stores/uiStore";
import "../src/index.css";

// Warm switches between seven loaded chats through the production tab strip,
// shortcuts and chat panel. Transcripts are in the store before the first
// switch, so nothing here measures replay.
const params = new URLSearchParams(location.search);
const rounds = Number(params.get("rounds") ?? 6);
const pause = Number(params.get("pause") ?? 350);
const SIZES = [150, 8, 150, 8, 150, 8, 150];
/** This chat stays scrolled to the middle of its history. */
const READING = 2;
const stamp = "2026-12-28T12:00:00Z";

const code = (turn: number) =>
  Array.from(
    { length: 10 },
    (_, i) => `  let value_${i} = compute(${turn}, ${i}).unwrap_or_default();`
  ).join("\n");
const answer = (chat: number, turn: number) =>
  `## Chat ${chat} turn ${turn}\n\n` +
  Array.from(
    { length: 5 },
    (_, i) =>
      `- Step ${i}: updated \`module_${turn}_${i}.rs\`, see [the docs](https://example.com/${turn}/${i}); **result** within budget.\n`
  ).join("") +
  "\n| Check | Result |\n| --- | --- |\n| tests | pass |\n| lint | pass |\n" +
  (turn % 3 === 0
    ? `\n\`\`\`rust\nfn sample() {\n${code(turn)}\n}\n\`\`\`\n`
    : "") +
  `\nChat ${chat} answer ${turn} ends here.\n`;

function transcript(chat: number, turns: number): ChatMessage[] {
  return Array.from({ length: turns }, (_, turn): ChatMessage[] => [
    {
      kind: "user",
      inputId: `input-${chat}-${turn}`,
      text: `Check item ${turn} in chat ${chat}.`,
      timestamp: stamp,
    },
    {
      kind: "tool_call",
      toolName: "Read",
      toolId: `tool-${chat}-${turn}`,
      input: JSON.stringify({ file_path: `/repo/src/item_${turn}.ts` }),
      timestamp: stamp,
    },
    {
      kind: "tool_result",
      toolId: `tool-${chat}-${turn}`,
      result: `export const item = ${turn};\n`.repeat(8),
      isError: false,
      timestamp: stamp,
    },
    {
      kind: "assistant",
      itemId: `answer-${chat}-${turn}`,
      text: answer(chat, turn),
      timestamp: stamp,
      lifecycle: "completed",
    },
  ]).flat();
}

let replayRequests = 0;
const nulls = new Map<string, unknown>([
  ["get_projects", []],
  ["get_current_project_path", "/repo"],
  ["get_current_project", "/repo"],
  ["get_local_file_roots", ["/repo"]],
  [
    "get_supported_local_chat_harnesses",
    { default_harness: "claude", harnesses: [], providers: [] },
  ],
  ["load_local_chat_project_history", { sessions: [], excludedIds: [] }],
  ["discover_local_chat_child_sessions", []],
  ["load_local_chat_annotations", []],
]);
mockIPC(
  (command, args) => {
    if (command === "load_local_chat_session_replay") replayRequests++;
    if (command === "analyze_tool_activities")
      return (args as { calls: unknown[] }).calls.map(() => ({
        operations: [],
      }));
    if (nulls.has(command)) return nulls.get(command);
    throw new Error(`Not available in this fixture: ${command}`);
  },
  { shouldMockEvents: true }
);

const chats = SIZES.map((turns, chat) => ({
  id: `chat-${chat}`,
  pane: `pane-${chat}`,
  turns,
  chat,
}));
const sessions = Object.fromEntries(
  chats.map(({ id, turns, chat }): [string, ChatSession] => {
    const messages = transcript(chat, turns);
    return [
      id,
      {
        id,
        label: `Chat ${chat}`,
        title: `Chat ${chat}`,
        messages,
        messageCount: messages.length,
        hasUserMessage: true,
        status: "open",
        harness: "claude",
        backendSessionId: null,
        providerResumeId: `provider-${chat}`,
        projectPath: "/repo",
        providerReplay: {
          kind: "loaded",
          generation: 1,
          lines: [],
          installedMessages: messages,
          cacheKey: "1",
          paging: { kind: "complete" },
          error: null,
        },
      },
    ];
  })
);
initializeProjectScope({ connection_id: "local", project_id: "fixture" });
useUIStore.getState().setChatPanelPresentation("expanded");
useChatStore.setState({
  sessions,
  activeSessionId: chats[0].id,
  paneLayout: {
    order: chats.map(({ id, pane }) => ({ id: pane, sessionId: id })),
    activeId: chats[0].pane,
  },
  panelOpen: true,
});

let reactMs = 0;
const parses: string[] = [];
(globalThis as { __richWork?: string[] }).__richWork = parses;
createRoot(document.getElementById("root")!).render(
  <QueryClientProvider client={queryClient}>
    <MemoryRouter>
      <Profiler
        id="chats"
        onRender={(_id, _phase, actual) => {
          reactMs += actual;
        }}
      >
        <div
          style={{
            position: "fixed",
            inset: "0 0 auto 0",
            height: 40,
            zIndex: 100,
          }}
        >
          <TitleBarChatTabs />
        </div>
        <ChatWindowManager />
      </Profiler>
    </MemoryRouter>
  </QueryClientProvider>
);

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
const frame = () => new Promise<void>((r) => requestAnimationFrame(() => r()));
/** Resolves after the next frame has been painted. */
const painted = async () => {
  await frame();
  await new Promise<void>((r) => {
    const { port1, port2 } = new MessageChannel();
    port1.onmessage = () => r();
    port2.postMessage(null);
  });
};
const shownPane = (chat: number) => {
  const pane = document.querySelector<HTMLElement>(
    `[data-pane-id="pane-${chat}"]`
  );
  return pane && pane.getClientRects().length > 0 ? pane : null;
};
const viewportOf = (chat: number) =>
  shownPane(chat)?.querySelector<HTMLElement>(
    '[data-testid="chat-messages-scroll"]'
  ) ?? null;

const readingKey = `user:input-${READING}-75`;
function readingOffset() {
  const viewport = viewportOf(READING);
  const row = viewport?.querySelector(`[data-history-key="${readingKey}"]`);
  return viewport && row
    ? row.getBoundingClientRect().top - viewport.getBoundingClientRect().top
    : NaN;
}
let expectedReading = NaN;

function drift(chat: number) {
  const viewport = viewportOf(chat);
  if (!viewport) return NaN;
  if (chat === READING) return readingOffset() - expectedReading;
  return viewport.scrollHeight - viewport.scrollTop - viewport.clientHeight;
}

/** The chat shows the rows the user left it at. */
function correct(chat: number) {
  const viewport = viewportOf(chat);
  if (!viewport) return false;
  if (chat === READING) return Math.abs(drift(chat)) <= 2;
  const rows = viewport.querySelectorAll<HTMLElement>("[data-history-key]");
  const last = rows[rows.length - 1];
  return (
    !!last?.textContent?.includes(
      `Chat ${chat} answer ${SIZES[chat] - 1} ends here`
    ) && drift(chat) <= 24
  );
}

interface Sample {
  input: "keyboard" | "mouse";
  chat: number;
  history: "short" | "long";
  blockMs: number;
  paintMs: number;
  reactMs: number;
  /** Markdown renders by the time the chat settled. */
  markdown: number;
  focused: boolean;
  draft: boolean;
  stayed: boolean;
  /** Distance from the expected position once settled, in CSS pixels. */
  drift: number;
}

async function activate(input: Sample["input"], chat: number): Promise<Sample> {
  reactMs = 0;
  parses.length = 0;
  const start = performance.now();
  if (input === "keyboard") {
    (document.activeElement ?? document.body).dispatchEvent(
      new KeyboardEvent("keydown", {
        key: "Tab",
        code: "Tab",
        ctrlKey: true,
        bubbles: true,
        cancelable: true,
      })
    );
  } else {
    const tab = [
      ...document.querySelectorAll<HTMLElement>('[data-testid="chat-tab"]'),
    ][chat];
    for (const type of [
      "pointerdown",
      "mousedown",
      "pointerup",
      "mouseup",
      "click",
    ])
      tab.dispatchEvent(
        new (type.startsWith("pointer") ? PointerEvent : MouseEvent)(type, {
          bubbles: true,
          cancelable: true,
          button: 0,
          detail: 1,
        })
      );
  }
  await Promise.resolve();
  await Promise.resolve();
  const blockMs = performance.now() - start;
  do {
    await painted();
    if (performance.now() - start > 10_000)
      throw new Error(`Chat ${chat} never showed its transcript`);
  } while (!correct(chat));
  const paintMs = performance.now() - start;
  const firstReact = reactMs;
  await sleep(pause);
  const composer = shownPane(chat)?.querySelector<HTMLTextAreaElement>(
    '[data-testid="local-chat-composer"]'
  );
  return {
    input,
    chat,
    history: SIZES[chat] > 50 ? "long" : "short",
    blockMs,
    paintMs,
    reactMs: firstReact,
    markdown: parses.length,
    focused: !!composer && document.activeElement === composer,
    draft: composer?.value === `Draft ${chat}`,
    stayed: correct(chat),
    drift: round(drift(chat)),
  };
}

const percentile = (values: number[], p: number) =>
  [...values].sort((a, b) => a - b)[
    Math.min(values.length - 1, Math.ceil(values.length * p) - 1)
  ] ?? 0;
const round = (n: number) => Math.round(n * 10) / 10;
const spread = (values: number[]) => ({
  median: round(percentile(values, 0.5)),
  p95: round(percentile(values, 0.95)),
});

type Bridge = {
  webkit?: {
    messageHandlers?: {
      memory?: { postMessage(value: null): Promise<number> };
    };
  };
};
/** Physical footprint of the page's process in MB; only the native host has it. */
const footprint = async () => {
  await sleep(1500);
  const bytes = await (
    window as Bridge
  ).webkit?.messageHandlers?.memory?.postMessage(null);
  return bytes ? round(bytes / 1024 / 1024) : null;
};
const nodes = () => document.querySelectorAll("*").length;

async function run() {
  await document.fonts.ready;
  for (const { id, chat } of chats)
    useUIStore.getState().setDraft(id, `Draft ${chat}`);
  await sleep(1500);
  const samples: Sample[] = [];
  // Warm up every tab once, and leave one chat in the middle of its history.
  for (let step = 1; step <= SIZES.length; step++) {
    const chat = step % SIZES.length;
    if (chat === READING) expectedReading = NaN;
    useChatStore.getState().focusPane(`pane-${chat}`);
    await sleep(800);
    if (chat === READING) {
      const viewport = viewportOf(chat)!;
      viewport.dispatchEvent(
        new WheelEvent("wheel", { deltaY: -200, bubbles: true })
      );
      viewport.scrollTop += readingOffset() - 120;
      await sleep(1000);
      viewport.scrollTop += readingOffset() - 120;
      await sleep(300);
      expectedReading = readingOffset();
    }
  }
  const before = { footprintMb: await footprint(), domNodes: nodes() };
  const requestsBefore = replayRequests;
  for (let i = 1; i <= rounds * SIZES.length; i++)
    samples.push(await activate("keyboard", i % SIZES.length));
  for (let i = 1; i <= rounds * SIZES.length; i++)
    samples.push(await activate("mouse", (i * 3) % SIZES.length));
  // Leave a long chat open: the rest of its history mounts without moving it.
  const settling = [];
  for (const chat of [READING, 4]) {
    await activate("mouse", chat);
    await activate("mouse", chat - 1);
    const gaps: number[] = [];
    let last = performance.now();
    let watching = true;
    let moved = 0;
    const settled = activate("mouse", chat);
    const watch = async () => {
      while (watching) {
        await painted();
        const now = performance.now();
        gaps.push(now - last);
        last = now;
        if (correct(chat) || moved)
          moved = Math.max(moved, Math.abs(drift(chat)));
      }
    };
    const watched = watch();
    await settled;
    await sleep(2500);
    watching = false;
    await watched;
    settling.push({
      reading: chat === READING,
      longestFrameMs: round(Math.max(...gaps.slice(1))),
      framesOver50Ms: gaps.slice(1).filter((gap) => gap > 50).length,
      largestMovePx: round(moved),
      rows: viewportOf(chat)!.querySelectorAll("[data-history-key]").length,
      expectedRows: SIZES[chat] * 2,
    });
  }
  const after = { footprintMb: await footprint(), domNodes: nodes() };

  const groups: Record<string, unknown> = {};
  for (const input of ["keyboard", "mouse"] as const)
    for (const history of ["short", "long"] as const) {
      const rows = samples.filter(
        (s) => s.input === input && s.history === history
      );
      groups[`${input}/${history}`] = {
        n: rows.length,
        firstCorrectPaintMs: spread(rows.map((s) => s.paintMs)),
        blockedMs: spread(rows.map((s) => s.blockMs)),
        reactMs: spread(rows.map((s) => s.reactMs)),
        markdownRenders: spread(rows.map((s) => s.markdown)),
      };
    }
  const report = {
    label: params.get("label") ?? "unlabelled",
    complete: true,
    userAgent: navigator.userAgent,
    viewport: [innerWidth, innerHeight],
    groups,
    settling,
    memory: { before, after },
    replayRequests: replayRequests - requestsBefore,
    lostFocus: samples.filter((s) => !s.focused).length,
    lostDrafts: samples.filter((s) => !s.draft).length,
    moved: samples.filter((s) => !s.stayed).length,
    samples: params.has("samples") ? samples : undefined,
  };
  await fetch("/results", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(report),
  });
  return report;
}

const w = window as unknown as {
  __run?: () => Promise<unknown>;
  __phase?: (name: string) => void;
};
w.__run = run;
if (params.get("auto") === "1")
  void run().catch((error: unknown) =>
    fetch("/results", {
      method: "POST",
      body: JSON.stringify({ complete: true, error: String(error) }),
    })
  );
