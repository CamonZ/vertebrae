import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { focusedPaletteScopes } from "../CommandPalette/paletteScopes";
import { CHANGES_COMMANDS } from "./chatShortcuts";
import { WorktreeChanges } from "./WorktreeChanges";
import {
  commands,
  type ComparisonScore,
  type WorktreeChange,
  type WorktreeChanges as Changes,
} from "../../bindings";
import type {
  AllChangesViewProps,
  JumpTarget,
} from "./workspace/AllChangesView";
import { useDocumentStore } from "./workspace/documentStore";
import { useChatSideColumnStore } from "../../stores/chatSideColumnStore";
import { useReviewedStore } from "./workspace/hunkWalk/reviewedSteps";

/*
 * The hunk walk in Changes against a model of the walk: a list of steps
 * (file, range, place), the current one and the reviewed ones. Generated
 * sequences of its keys (⌥↑/↓, ⌥⇧↑/↓, v, from the diff's line cursor or
 * the pane), clicks in the queue, references into the comparison and
 * switches to the line diff and back must leave Changes where the model
 * says: the position and reviewed count, the queue's current and reviewed
 * entries, the step's own diff, the line cursor on the step a move went to,
 * and the keys with that cursor whenever they were with it before.
 */

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn(), Channel: class {} }));
const model = vi.hoisted(() => ({ ready: false }));
vi.mock("../settings/vertebraeModel/useVertebraeModel", () => ({
  useVertebraeModel: () => ({
    snapshot: model.ready
      ? { status: { state: "ready", directory: "/model" } }
      : null,
  }),
}));
vi.mock("./workspace/useWorktreeWatch", () => ({
  useWorktreeWatch: vi.fn(() => null),
}));
vi.mock("../../bindings", () => ({
  commands: {
    startComparisonScoring: vi
      .fn()
      .mockResolvedValue({ status: "ok", data: null }),
    loadWorktreeChanges: vi.fn(),
    splitCodeBlocks: vi.fn(),
    listComparisonChoices: vi
      .fn()
      .mockResolvedValue({ status: "ok", data: [] }),
    listWorktreeDirectory: vi.fn().mockResolvedValue({
      status: "ok",
      data: { path: "", entries: [], truncated: false },
    }),
    worktreeFileExists: vi.fn().mockResolvedValue({ status: "ok", data: true }),
  },
}));
// Pierre stand-in: the files it is given, the jump it is asked for, a line
// cursor host, and the top line in view (where a jump with `keep` put it).
vi.mock("./workspace/AllChangesView", () => ({
  default: ({ files, jumpTarget, viewportRef }: AllChangesViewProps) => {
    if (viewportRef)
      viewportRef.current = () =>
        jumpTarget?.line === undefined
          ? null
          : {
              path: jumpTarget.path,
              line: jumpTarget.line,
              side: jumpTarget.side ?? "new",
            };
    return (
      <div data-testid="all-diffs">
        <div
          role="group"
          aria-label="Code diff selection"
          tabIndex={0}
          data-diff-cursor-host=""
        />
        {files.map((file) => (
          <pre key={file.path} aria-label={`Diff for ${file.path}`}>
            {file.patch}
          </pre>
        ))}
        <output aria-label="Jump target">
          {jumpTarget
            ? `${jumpTarget.path}:${jumpTarget.line ?? ""}:${jumpTarget.side ?? ""}`
            : ""}
        </output>
      </div>
    );
  },
}));

const load = vi.mocked(commands.loadWorktreeChanges);
const split = vi.mocked(commands.splitCodeBlocks);

function change(
  path: string,
  status: WorktreeChange["status"],
  body: string[]
): WorktreeChange {
  const added = status === "added";
  const deleted = status === "deleted";
  return {
    path,
    old_path: null,
    status,
    marker: null,
    totals: {
      files: 1,
      additions: body.filter((line) => line.startsWith("+")).length,
      deletions: body.filter((line) => line.startsWith("-")).length,
      binary_files: 0,
    },
    patch: [
      `diff --git a/${path} b/${path}`,
      `--- ${added ? "/dev/null" : `a/${path}`}`,
      `+++ ${deleted ? "/dev/null" : `b/${path}`}`,
      ...body,
      "",
    ].join("\n"),
  } as WorktreeChange;
}

const NEW_LINES = Array.from(
  { length: 12 },
  (_, i) => `+const n${i + 1} = ${i};`
);
const changes: Changes = {
  base_branch: "refs/heads/main",
  base_unavailable: null,
  comparison: {
    base_commit: "base-sha",
    selected_base_commit: "base-sha",
    target_commit: "head-sha",
    working_tree: true,
    merge_base: true,
  },
  totals: { files: 4, additions: 17, deletions: 5, binary_files: 0 },
  files: [
    change("src/a.ts", "modified", [
      "@@ -1,2 +1,2 @@",
      " one",
      "-two",
      "+TWO",
      "@@ -10,2 +10,2 @@",
      " ten",
      "-eleven",
      "+ELEVEN",
      "@@ -20,2 +20,3 @@",
      " twenty",
      " twentyone",
      "+twentytwo",
    ]),
    change("src/b.ts", "modified", ["@@ -5 +5 @@", "-five", "+FIVE"]),
    change("src/new.ts", "added", ["@@ -0,0 +1,12 @@", ...NEW_LINES]),
    change("gone.txt", "deleted", ["@@ -1 +0,0 @@", "-bye"]),
  ],
} as Changes;

/** The walk's steps: file, queue label, place, and text only its diff has. */
const STEPS = [
  { path: "src/a.ts", range: "L1–2", line: 2, side: "old", text: "+TWO" },
  { path: "src/a.ts", range: "L10–11", line: 11, side: "old", text: "+ELEVEN" },
  {
    path: "src/a.ts",
    range: "L20–22",
    line: 22,
    side: "new",
    text: "+twentytwo",
  },
  { path: "src/b.ts", range: "L5", line: 5, side: "old", text: "+FIVE" },
  {
    path: "src/new.ts",
    range: "L1–6",
    line: 1,
    side: "new",
    text: "+const n1 ",
  },
  {
    path: "src/new.ts",
    range: "L7–12",
    line: 7,
    side: "new",
    text: "+const n7 ",
  },
  { path: "gone.txt", range: "L1", line: 1, side: "old", text: "-bye" },
] as const;
type Step = (typeof STEPS)[number];

/** New-side lines a reference can name, by the step holding them. */
const REFERENCES = [
  { step: 0, line: 2 },
  { step: 1, line: 11 },
  { step: 2, line: 22 },
  { step: 3, line: 5 },
  ...[1, 2, 3, 4, 5, 6].map((line) => ({ step: 4, line })),
  ...[7, 8, 9, 10, 11, 12].map((line) => ({ step: 5, line })),
];

interface Model {
  index: number;
  reviewed: Set<number>;
  /** Where the walk last put the line cursor (the step it moved to). */
  cursor: Step | null;
  /** The step's line cursor has the keys; null where the model doesn't say. */
  focused: boolean | null;
  filesOpen: boolean;
  nonce: number;
  trace: string[];
  rerender(jump: JumpTarget): void;
}

const fileStart = (index: number) => {
  let start = index;
  while (start > 0 && STEPS[start - 1].path === STEPS[index].path) start--;
  return start;
};
const clamp = (index: number) => Math.min(Math.max(index, 0), STEPS.length - 1);

function expectModel(m: Model) {
  const walk = screen.getByRole("region", { name: "Hunk walk" });
  expect(within(walk).getByText(/^Hunk \d+ of/)).toHaveTextContent(
    `Hunk ${m.index + 1} of ${STEPS.length} · ${m.reviewed.size} reviewed`
  );
  const step = STEPS[m.index];
  const diff = within(walk).getByLabelText(`Diff for ${step.path}`);
  expect(diff).toHaveTextContent(step.text);
  for (const other of STEPS)
    if (other.path === step.path && other !== step)
      expect(diff).not.toHaveTextContent(other.text);
  expect(
    within(walk).getByRole("button", { name: /Mark reviewed|Reviewed ✓/ })
  ).toHaveAttribute("aria-pressed", String(m.reviewed.has(m.index)));
  const cursor =
    useChatSideColumnStore.getState().bySession.chat?.changes["/worktree"]
      ?.cursor ?? null;
  expect(cursor).toEqual(
    m.cursor && {
      path: m.cursor.path,
      range: {
        start: m.cursor.line,
        end: m.cursor.line,
        side: m.cursor.side === "old" ? "deletions" : "additions",
      },
    }
  );
  if (m.focused !== null)
    expect(
      document.activeElement ===
        within(walk).getByRole("group", { name: "Code diff selection" })
    ).toBe(m.focused);
  if (!m.filesOpen) return;
  const queue = screen.getByRole("navigation", { name: "Changed files" });
  const entries = within(queue)
    .getAllByRole("list")
    .filter((list) => list.getAttribute("aria-label")?.startsWith("Hunks in"))
    .flatMap((list) => within(list).getAllByRole("button"));
  expect(
    entries.map((entry) => entry.textContent?.replace("Reviewed", ""))
  ).toEqual(
    STEPS.map((each, i) => `${m.reviewed.has(i) ? "✓" : ""}${each.range}`)
  );
  expect(
    entries.map((entry) => entry.getAttribute("aria-current") === "step")
  ).toEqual(STEPS.map((_, i) => i === m.index));
  expect(
    entries[m.index]
      .closest("[data-changes-path]")
      ?.getAttribute("data-changes-path")
  ).toBe(step.path);
}

const ran = new Map<string, number>();
/**
 * The first divergence, with the rules that led to it: shrinking a UI
 * machine can outlast the test, which then fails with this unshrunk trace.
 */
let firstFailure: string | null = null;
let aborted = false;
const settle = async (m: Model, rule: string) => {
  ran.set(rule, (ran.get(rule) ?? 0) + 1);
  m.trace.push(rule);
  // A move can queue focus restoration even if the current cursor stays
  // focused. Finish that frame before the oracle or the next generated action.
  await act(
    () => new Promise<void>((resolve) => requestAnimationFrame(() => resolve()))
  );
  try {
    await waitFor(() => expectModel(m), { timeout: 100 });
  } catch (error) {
    firstFailure ??= `${m.trace.join(" → ")}\n${String(error)}`;
    throw error;
  }
};

/**
 * Press a walk key in the step's line cursor or elsewhere in Changes (the
 * walk's review button), moving focus there first as a reader would.
 */
function press(tc: hegel.TestCase, m: Model, init: KeyboardEventInit) {
  const walk = screen.getByRole("region", { name: "Hunk walk" });
  const inCursor = tc.draw(gs.booleans());
  const target = inCursor
    ? within(walk).getByRole("group", { name: "Code diff selection" })
    : within(walk).getByRole("button", { name: /Mark reviewed|Reviewed ✓/ });
  (document.activeElement as HTMLElement | null)?.blur();
  target.focus();
  m.focused = inCursor;
  fireEvent.keyDown(target, init);
}

/** The walk went from `from` to the model's step: the cursor went with it. */
function moved(m: Model, from: number) {
  if (m.index !== from) m.cursor = STEPS[m.index];
}

const machine: hegel.stateful.StateMachine<Model> = {
  rules: {
    async move(tc, m) {
      const down = tc.draw(gs.booleans());
      press(tc, m, { key: down ? "ArrowDown" : "ArrowUp", altKey: true });
      const from = m.index;
      m.index = clamp(m.index + (down ? 1 : -1));
      moved(m, from);
      await settle(m, "move");
    },
    async moveFile(tc, m) {
      const down = tc.draw(gs.booleans());
      press(tc, m, {
        key: down ? "ArrowDown" : "ArrowUp",
        altKey: true,
        shiftKey: true,
      });
      const from = m.index;
      if (down) {
        let next = m.index;
        while (next < STEPS.length && STEPS[next].path === STEPS[m.index].path)
          next++;
        if (next < STEPS.length) m.index = next;
      } else {
        const start = fileStart(m.index);
        m.index = start < m.index ? start : fileStart(Math.max(start - 1, 0));
      }
      moved(m, from);
      await settle(m, "moveFile");
    },
    async review(tc, m) {
      const byKey = tc.draw(gs.booleans());
      if (byKey) press(tc, m, { key: "v" });
      else
        fireEvent.click(
          screen.getByRole("button", { name: /Mark reviewed|Reviewed ✓/ })
        );
      if (m.reviewed.delete(m.index)) {
        // Unmarking stays on the step.
      } else {
        m.reviewed.add(m.index);
        const from = m.index;
        m.index = clamp(m.index + 1);
        moved(m, from);
      }
      await settle(m, "review");
    },
    async pickInQueue(tc, m) {
      tc.assume(m.filesOpen);
      const target = tc.draw(
        gs.integers({ minValue: 0, maxValue: STEPS.length - 1 })
      );
      const queue = screen.getByRole("navigation", { name: "Changed files" });
      const list = within(queue).getByRole("list", {
        name: `Hunks in ${STEPS[target].path.split("/").pop()}`,
      });
      fireEvent.click(
        within(list).getByRole("button", {
          name: new RegExp(`${STEPS[target].range}$`),
        })
      );
      m.index = target;
      m.cursor = STEPS[target];
      await settle(m, "pickInQueue");
    },
    async reference(tc, m) {
      const reference = tc.draw(gs.sampledFrom(REFERENCES));
      m.rerender({
        path: STEPS[reference.step].path,
        line: reference.line,
        nonce: ++m.nonce,
      });
      // Another step's diff replaces the one that had the keys.
      if (reference.step !== m.index && m.focused) m.focused = false;
      m.index = reference.step;
      // References open beside a collapsed explorer.
      m.filesOpen = false;
      await settle(m, "reference");
    },
    async showFiles(tc, m) {
      tc.assume(!m.filesOpen);
      fireEvent.click(screen.getByRole("button", { name: "Show files" }));
      m.filesOpen = true;
      await settle(m, "showFiles");
    },
    async lineDiffAndBack(_tc, m) {
      const reading = screen.getByRole("radiogroup", {
        name: "Read changes as",
      });
      // A clicked choice would keep the keys, so ↑/↓ would flip it back.
      const choose = (name: string) => {
        const choice = within(reading).getByRole("radio", { name });
        choice.focus();
        fireEvent.click(choice);
      };
      choose("Line diff");
      // The line diff opens at the step's file and first changed line, with
      // its line cursor holding the keys.
      const step = STEPS[m.index];
      await waitFor(() => {
        expect(screen.queryByRole("region", { name: "Hunk walk" })).toBeNull();
        expect(screen.getByLabelText("Jump target")).toHaveTextContent(
          `${step.path}:${step.line}:${step.side}`
        );
        expect(
          document.activeElement?.closest("[data-diff-cursor-host]")
        ).not.toBeNull();
      });
      choose("Hunk walk");
      await screen.findByRole("region", { name: "Hunk walk" });
      m.focused = true;
      await settle(m, "lineDiffAndBack");
    },
  },
};

beforeEach(() => {
  load.mockReset();
  load.mockResolvedValue({ status: "ok", data: changes });
  split.mockReset();
  split.mockImplementation(async (files) => ({
    status: "ok",
    data: files.map((file) =>
      file.path === "src/new.ts"
        ? [
            { start: 1, end: 5 },
            { start: 7, end: 12 },
          ]
        : null
    ),
  }));
});
afterEach(() => {
  model.ready = false;
  useChatSideColumnStore.getState().forget();
  useDocumentStore.setState({ workspaces: {} });
  useReviewedStore.setState({ marks: {}, saved: new Set() });
});

/** Report a divergence this long after starting, even mid-shrink. */
const DEADLINE_MS = 60_000;

test(
  "generated walk keys, queue picks, references and line-diff round trips match the walk model",
  async () => {
    const run = hegel.testAsync(
      async (tc) => {
        if (aborted) return;
        useChatSideColumnStore.getState().forget();
        useReviewedStore.setState({ marks: {}, saved: new Set() });
        const view = render(
          <WorktreeChanges sessionId="chat" worktreePath="/worktree" />
        );
        const m: Model = {
          index: 0,
          reviewed: new Set(),
          cursor: null,
          focused: null,
          filesOpen: true,
          nonce: 0,
          trace: [],
          rerender: (jump) =>
            view.rerender(
              <WorktreeChanges
                sessionId="chat"
                worktreePath="/worktree"
                sourceJump={jump}
              />
            ),
        };
        try {
          const reading = await screen.findByRole("radiogroup", {
            name: "Read changes as",
          });
          fireEvent.click(
            within(reading).getByRole("radio", { name: "Hunk walk" })
          );
          await screen.findByRole("region", { name: "Hunk walk" });
          await settle(m, "start");
          await hegel.stateful.runAsync(tc, machine, m, { stepCount: 12 });
        } finally {
          view.unmount();
        }
      },
      { testCases: 25 }
    );
    let timer: ReturnType<typeof setTimeout> | undefined;
    const deadline = new Promise<false>((resolve) => {
      timer = setTimeout(() => resolve(false), DEADLINE_MS);
    });
    const finished = await Promise.race([
      run.then(() => true),
      deadline,
    ]).finally(() => clearTimeout(timer));
    if (!finished) {
      aborted = true;
      await run.catch(() => {});
      throw new Error(
        `Walk model diverged (unshrunk; shrinking hit the deadline):\n${firstFailure ?? "no divergence recorded"}`
      );
    }
    for (const rule of Object.keys(machine.rules))
      expect(ran.get(rule) ?? 0, rule).toBeGreaterThan(0);
  },
  DEADLINE_MS + 30_000
);

test("new files are cut once per text, not on every refresh", async () => {
  const view = render(
    <WorktreeChanges sessionId="chat" worktreePath="/worktree" />
  );
  const reading = await screen.findByRole("radiogroup", {
    name: "Read changes as",
  });
  fireEvent.click(within(reading).getByRole("radio", { name: "Hunk walk" }));
  await screen.findByRole("region", { name: "Hunk walk" });
  expect(split).toHaveBeenCalledTimes(1);
  expect(split.mock.calls[0][0]).toEqual([
    {
      path: "src/new.ts",
      source: NEW_LINES.map((line) => line.slice(1)).join("\n"),
    },
  ]);
  // Back to the line diff and into the walk again: the cut is kept.
  fireEvent.click(within(reading).getByRole("radio", { name: "Line diff" }));
  fireEvent.click(within(reading).getByRole("radio", { name: "Hunk walk" }));
  await screen.findByRole("region", { name: "Hunk walk" });
  expect(split).toHaveBeenCalledTimes(1);
  view.unmount();
});

test("a failed cut keeps a new file as one step", async () => {
  split.mockResolvedValue({ status: "error", error: { message: "no parser" } });
  const error = vi.spyOn(console, "error").mockImplementation(() => {});
  render(<WorktreeChanges sessionId="chat" worktreePath="/worktree" />);
  const reading = await screen.findByRole("radiogroup", {
    name: "Read changes as",
  });
  fireEvent.click(within(reading).getByRole("radio", { name: "Hunk walk" }));
  const walk = await screen.findByRole("region", { name: "Hunk walk" });
  expect(within(walk).getByText(/^Hunk \d+ of/)).toHaveTextContent(
    "Hunk 1 of 6 · 0 reviewed"
  );
  expect(error).toHaveBeenCalled();
  error.mockRestore();
});

test.each(["diff", "hunk"] as const)(
  "walk header tracks the score stream with %s first",
  async (first) => {
    model.ready = true;
    render(<WorktreeChanges sessionId="chat" worktreePath="/worktree" />);
    const reading = await screen.findByRole("radiogroup", {
      name: "Read changes as",
    });
    fireEvent.click(within(reading).getByRole("radio", { name: "Hunk walk" }));
    const walk = await screen.findByRole("region", { name: "Hunk walk" });
    const button = within(walk).getByRole("button", { name: /Mark reviewed/ });
    button.focus();
    const channel = vi.mocked(commands.startComparisonScoring).mock
      .lastCall![4];
    const emit = (
      kind: ComparisonScore["kind"],
      line = 1,
      path = "src/a.ts",
      importance = "medium"
    ) => {
      act(() =>
        channel.onmessage({
          path,
          kind,
          line,
          end_line: line,
          // The scorer reads its signals from these heads; see code-scoring.
          signals:
            kind === "diff"
              ? [
                  {
                    head: "aposd_diff",
                    probe: "s2_4_diff_adds_special_case",
                    confidence: 0.5,
                    band: "moderate",
                  },
                ]
              : [],
          scores: {
            gguf_sha256: "model",
            ui_hidden_probes: ["hidden"],
            heads:
              kind === "diff"
                ? {
                    aposd_diff: {
                      hidden: 1,
                      s2_4_diff_adds_special_case: 0.5,
                      weak: 0.499,
                    },
                  }
                : {
                    hunk_doing: {
                      behaviour_change: 0.1,
                      fix: 0.3,
                      new_behaviour: 0.6,
                    },
                    hunk_importance: {
                      low: 0.05,
                      medium: 0.05,
                      high: 0.05,
                      [importance]: 0.9,
                    },
                  },
          },
        })
      );
    };
    emit("hunk", 10);
    emit("diff", 1, "other");
    expect(within(walk).queryByLabelText("Model’s hunk read")).toBeNull();
    for (const kind of [first, first === "diff" ? "hunk" : "diff"] as const) {
      emit(kind);
      const read = within(walk).getByLabelText("Model’s hunk read");
      if (kind === "diff" || first === "diff") {
        const chips = within(read).getByRole("group", {
          name: "Change signals",
        });
        expect(
          within(chips)
            .getAllByRole("button")
            .map((chip) => chip.textContent)
        ).toEqual(["adds a special case, moderate signal"]);
      } else
        expect(
          within(read).queryByRole("group", { name: "Change signals" })
        ).toBeNull();
      if (kind === "hunk" || first === "hunk") {
        expect(read).toHaveTextContent("new behaviour (runner-up: fix)");
        expect(
          within(read).getByLabelText("Importance: medium")
        ).toHaveTextContent("●●○");
      } else expect(read).not.toHaveTextContent("runner-up");
      expect(button).toHaveFocus();
      expect(walk).toHaveTextContent("Hunk 1 of 7");
    }

    emit("hunk", 7, "src/new.ts", "low");
    emit("hunk", 1, "gone.txt", "high");
    // In source order the last three steps are the two new-file pieces
    // and a deletion. Only the second piece and the deletion were scored.
    const expectedPips = ["●●○", null, null, null, "●○○", "●●●"];
    for (const pips of expectedPips) {
      fireEvent.click(within(walk).getByRole("button", { name: /Next/ }));
      const importance = within(walk).queryByRole("img", {
        name: /^Importance:/,
      });
      if (pips) expect(importance).toHaveTextContent(pips);
      else expect(importance).toBeNull();
    }
  }
);

test("the labels shortcut follows score availability and remembers its choice without rescoring", async () => {
  model.ready = true;
  const start = vi.mocked(commands.startComparisonScoring);
  start.mockClear();
  localStorage.removeItem("changes-block-labels");
  try {
    const view = render(
      <WorktreeChanges sessionId="chat" worktreePath="/worktree" />
    );
    await waitFor(() => expect(start).toHaveBeenCalled());
    expect(screen.queryByRole("button", { name: /Block labels/ })).toBeNull();
    const paletteToggle = () =>
      focusedPaletteScopes(
        screen.getByRole("radiogroup", { name: "Read changes as" })
      )
        .contexts.find((scope) => scope.id === "changes")
        ?.items.find((item) => item.label === CHANGES_COMMANDS.blockLabels);
    expect(paletteToggle()).toBeUndefined();
    const calls = start.mock.calls.length;
    const score: ComparisonScore = {
      kind: "block",
      line: 1,
      end_line: 2,
      path: "src/a.ts",
      scores: {
        gguf_sha256: "model",
        heads: { block_form: { checks: 1 } },
        ui_hidden_probes: [],
      },
      signals: [],
    };
    act(() => start.mock.lastCall![4].onmessage(score));
    const button = screen.getByRole("button", { name: /Block labels/ });
    expect(button).toHaveAttribute("aria-pressed", "true");
    fireEvent.keyDown(button, { key: "m" });
    expect(button).toHaveAttribute("aria-pressed", "false");
    const toggle = paletteToggle();
    expect(toggle).toBeDefined();
    await act(async () => {
      await toggle!.run();
    });
    expect(button).toHaveAttribute("aria-pressed", "true");
    fireEvent.click(button);
    expect(start.mock.calls).toHaveLength(calls);
    view.unmount();
    render(<WorktreeChanges sessionId="chat" worktreePath="/worktree" />);
    await waitFor(() => expect(start.mock.calls.length).toBeGreaterThan(calls));
    act(() => start.mock.lastCall![4].onmessage(score));
    expect(
      screen.getByRole("button", { name: /Block labels/ })
    ).toHaveAttribute("aria-pressed", "false");
  } finally {
    localStorage.removeItem("changes-block-labels");
  }
});
