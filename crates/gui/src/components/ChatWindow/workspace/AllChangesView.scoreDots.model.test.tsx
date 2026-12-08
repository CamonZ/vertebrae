import {
  act,
  cleanup,
  fireEvent,
  render,
  within,
} from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { CodeViewDiffItem } from "@pierre/diffs/react";
import { parsePatch } from "../../thread/toolChange/diffLineMapper";
import AllChangesView from "./AllChangesView";
import { ComparisonScores } from "./comparisonScores";
import { HunkRead } from "./hunkWalk/HunkRead";
import {
  drawScores,
  type DrawnScores,
  type ExpectedDot,
  type Marked,
} from "./scoreDots.fixture";
import {
  draw,
  drawn,
  forgetDrawn,
  rowKey,
  rowsByPath,
} from "./scoreDots.pierre.fixture";
import { SignalChips } from "./signals/SignalChip";
import { drawComparison } from "./walkFocus.fixture";

vi.mock("@pierre/diffs/react", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@pierre/diffs/react")>()),
  CodeView: (await import("./PierreStandIn.fixture")).CodeView,
}));

function rowOf(mark: Marked): string | undefined {
  const row = rowsByPath
    .get(mark.path)
    ?.find(
      (row) =>
        (mark.side === "additions" ? row.newLine : row.oldLine) === mark.line
    );
  return row && rowKey(row);
}

function present<T>(value: T | null | undefined): T {
  if (value == null) throw new Error("expected a rendered node");
  return value;
}

async function settle(interaction: () => void) {
  await act(() => {
    interaction();
    return Promise.resolve();
  });
}

const FILE_DOT = "file";

interface World extends DrawnScores {
  view: ReturnType<typeof render>;
  paths: readonly string[];
  opened: Map<string, string>;
  rerender: () => void;
}

const section = (world: World, path: string) =>
  present(
    world.view.container.querySelector<HTMLElement>(
      `section[aria-label="diff ${CSS.escape(path)}"]`
    )
  );

const fileDot = (world: World, path: string) =>
  within(section(world, path)).queryByRole("button", {
    name: "Model’s read of this file",
  });

const lineDots = (path: string) => [
  ...present(
    drawn.get(path)?.element.shadowRoot
  ).querySelectorAll<HTMLButtonElement>("[data-score-dot]"),
];

const dotAt = (mark: Marked) =>
  lineDots(mark.path).find(
    (dot) => present(dot.parentElement).dataset.row === rowOf(mark)
  );

const dotFor = (world: World, path: string, key: string) =>
  key === FILE_DOT
    ? fileDot(world, path)
    : dotAt(present(world.expected.get(key)));

const readsOf = (world: World, path: string) =>
  within(section(world, path)).queryAllByRole("region", {
    name: /^Model’s read of/,
  });

function expectDots(world: World) {
  for (const path of world.paths) {
    const own = [...world.expected.values()].filter((m) => m.path === path);
    const dots = lineDots(path);
    expect(
      dots.map((dot) => present(dot.parentElement).dataset.row).sort()
    ).toEqual(own.map((m) => present(rowOf(m))).sort());
    for (const dot of dots)
      expect(dot.parentElement).toHaveAttribute("data-column-number");
    expect(fileDot(world, path) !== null, path).toBe(
      world.firingFiles.has(path)
    );
    expectOpen(world, path, dots);
  }
}

function expectOpen(world: World, path: string, dots: HTMLButtonElement[]) {
  const open = world.opened.get(path);
  const header = fileDot(world, path);
  const expanded = [...dots, ...(header ? [header] : [])].filter(
    (dot) => dot.getAttribute("aria-expanded") === "true"
  );
  const reads = readsOf(world, path);

  expect(expanded).toEqual(open ? [dotFor(world, path, open)] : []);
  expect(reads.length).toBe(open ? 1 : 0);
  if (open === FILE_DOT)
    expect(
      within(present(reads[0])).getByRole("group", {
        name: "Whole file signals",
      })
    ).toBeInTheDocument();
  else if (open)
    expectWalkRead(world, present(reads[0]), present(world.expected.get(open)));
}

function expectWalkRead(world: World, read: HTMLElement, at: ExpectedDot) {
  const walk = render(
    <ComparisonScores.Provider value={world.scores}>
      {at.step && <HunkRead step={at.step} opensFile={false} />}
    </ComparisonScores.Provider>
  );
  const fnChips = render(
    <>{at.fn && <SignalChips signals={at.fn.signals} label="Signals" />}</>
  );

  const walkDoing =
    walk.container.querySelector<HTMLElement>(".hunk-read-doing");
  const dotDoing = read.querySelector<HTMLElement>(".hunk-read-doing");
  expect(dotDoing?.firstChild?.textContent).toBe(
    walkDoing?.firstChild?.textContent
  );
  expect(dotDoing?.dataset.band).toBe(walkDoing?.dataset.band);
  if (walkDoing)
    expect(walkDoing.title).toContain(
      present(read.querySelector(".hunk-read-meaning")).textContent
    );

  const pips = (root: ParentNode) => {
    const dots = root.querySelector(".hunk-read-dots");
    return dots && [dots.getAttribute("aria-label"), dots.textContent];
  };
  expect(pips(read)).toEqual(pips(walk.container));

  const chips = (root: HTMLElement) =>
    within(root)
      .queryAllByRole("button")
      .filter((button) => button.hasAttribute("aria-haspopup"))
      .map((chip) => chip.textContent);
  expect(chips(read)).toEqual(chips(fnChips.container));

  walk.unmount();
  fnChips.unmount();
}

async function clickDot(world: World, path: string, tc: hegel.TestCase) {
  const keys = [
    ...[...world.expected].flatMap(([key, m]) =>
      m.path === path ? [key] : []
    ),
    ...(world.firingFiles.has(path) ? [FILE_DOT] : []),
  ];
  if (!keys.length) return;

  const key = tc.draw(gs.sampledFrom(keys));
  const dot = present(dotFor(world, path, key));
  await settle(() => fireEvent.click(dot));

  if (world.opened.get(path) === key) world.opened.delete(path);
  else world.opened.set(path, key);
  expectFocused(present(dotFor(world, path, key)));
}

function expectFocused(dot: HTMLElement) {
  expect((dot.getRootNode() as Document | ShadowRoot).activeElement).toBe(dot);
}

async function escapeRead(world: World, path: string) {
  const key = world.opened.get(path);
  if (!key) return;

  const read = present(readsOf(world, path)[0]);
  await settle(() => fireEvent.keyDown(read, { key: "Escape" }));
  world.opened.delete(path);

  expectFocused(present(dotFor(world, path, key)));
}

async function recycleRows(world: World, path: string) {
  const item = present(drawn.get(path));
  const fresh = draw({ id: path } as CodeViewDiffItem);
  present(item.element.shadowRoot).replaceChildren(
    ...present(fresh.element.shadowRoot).childNodes
  );
  fresh.element.remove();

  await settle(world.rerender);
}

beforeEach(() => {
  vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => {
    callback(0);
    return 0;
  });
  vi.stubGlobal("cancelAnimationFrame", () => {});
});
afterEach(() => {
  cleanup();
  rowsByPath.clear();
  forgetDrawn();
  vi.unstubAllGlobals();
});

test(
  "dots mark exactly the scored hunks, functions and files, and open the walk's read one at a time",
  () =>
    hegel.testAsync(
      async (tc) => {
        cleanup();
        const { files, parsed, steps } = drawComparison(tc);
        rowsByPath.clear();
        forgetDrawn();
        for (const file of files)
          rowsByPath.set(
            file.path,
            parsePatch(file.patch).flatMap((patch) =>
              patch.hunks.flatMap((hunk) => hunk.rows)
            )
          );
        const drawnScores = drawScores(
          tc,
          files,
          steps,
          (path) => rowsByPath.get(path) ?? []
        );

        const changes = () => (
          <ComparisonScores.Provider value={drawnScores.scores}>
            <AllChangesView
              files={files}
              parsedPatches={parsed}
              jumpTarget={null}
              onOpen={() => {}}
            />
          </ComparisonScores.Provider>
        );
        const view = render(changes());
        const world: World = {
          ...drawnScores,
          view,
          paths: files.map((file) => file.path),
          opened: new Map(),
          rerender: () => {
            view.rerender(changes());
          },
        };
        await settle(() => {});
        expectDots(world);

        const actions = tc.draw(gs.integers({ minValue: 1, maxValue: 10 }));
        for (let n = 0; n < actions; n++) {
          const path = tc.draw(gs.sampledFrom(world.paths));
          const action = tc.draw(
            gs.sampledFrom([clickDot, escapeRead, recycleRows])
          );
          await action(world, path, tc);
          expectDots(world);
        }
      },
      { testCases: 60 }
    ),
  60_000
);
