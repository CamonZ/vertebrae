import { expect, it } from "vitest";
import { actions, failure, input, load, loaded, page, reopen, seed, session, user } from "./chatFixture";
import { hasOlder, replayLinesToChatMessages } from "./replay";
import { CURSOR_CACHE, WINDOW_PAGES } from "./historyWindow";

async function openHistory(count: number) {
  const id = seed();
  const events = Array.from({ length: count }, (_, n) => input(n, `Message ${String(n)}`));
  const request = load().mockImplementation(({ cursor }) => {
    const end = cursor === null ? count : Number(cursor);
    const start = Math.max(0, end - 2);

    return Promise.resolve(page(events.slice(start, end), start ? String(start) : null));
  });

  reopen(id);
  await loaded(id);

  const oracle = replayLinesToChatMessages(events, session(id));
  function check(first: number, last: number) {
    const current = session(id);
    const replay = current.providerReplay;
    if (replay?.kind !== "loaded") throw new Error("Missing replay");

    expect(replay.error).toBeNull();
    expect(replay.history?.messages ?? current.messages).toEqual(oracle.slice(first, last));
    expect(hasOlder(replay)).toBe(first > 0);
    expect(replay.lines.length).toBeLessThanOrEqual(WINDOW_PAGES * 2);
    expect(replay.history?.pages.length ?? 0).toBeLessThanOrEqual(WINDOW_PAGES);
    expect(replay.history?.newer.length ?? 0).toBeLessThanOrEqual(CURSOR_CACHE);
  }

  return { id, request, check };
}

it("traverses past cursor eviction and returns to the live tail with no missing or duplicated rows", async () => {
  const count = 84;
  const { id, check } = await openHistory(count);
  check(count - 2, count);

  for (let first = count - 4; first >= 0; first -= 2) {
    expect(await actions.loadOlderReplayMessages(id)).toBe(true);
    check(first, Math.min(first + 8, count));
  }

  for (let first = 2; first <= count - 8; first += 2) {
    expect(await actions.loadNewerReplayMessages(id)).toBe(true);
    check(first, first + 8);
  }

  expect(await actions.loadNewerReplayMessages(id)).toBe(false);
});

it("keeps live arrivals through a direction change and discards a late response after jumping", async () => {
  const { id, request, check } = await openHistory(20);
  for (let i = 0; i < 6; i++) await actions.loadOlderReplayMessages(id);
  check(6, 14);

  const live = user("Live");
  actions.addMessage(id, live);
  await actions.loadNewerReplayMessages(id);
  check(8, 16);

  let finish!: (value: ReturnType<typeof page>) => void;
  request.mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }));
  const pending = actions.loadOlderReplayMessages(id);
  expect(await actions.loadNewerReplayMessages(id)).toBe(false);

  actions.jumpToLatest(id);
  const latest = session(id);
  finish(page([input(1, "Late")]));
  expect(await pending).toBe(false);
  expect(session(id)).toBe(latest);
  expect(latest.messages.at(-1)).toEqual(live);
});

it("reopens the same revision at the saved page and can return to the newest messages", async () => {
  const { id, check } = await openHistory(24);
  for (let i = 0; i < 7; i++) await actions.loadOlderReplayMessages(id);
  check(8, 16);

  reopen(id);
  await expect.poll(() => {
    const replay = session(id).providerReplay;
    return replay?.kind === "loaded" && replay.history?.depth;
  }).toBe(4);
  check(8, 16);

  for (let i = 0; i < 4; i++) await actions.loadNewerReplayMessages(id);
  check(16, 24);
});


it("retries the same newer cursor without exposing a partial window", async () => {
  const { id, request, check } = await openHistory(24);
  for (let i = 0; i < 6; i++) await actions.loadOlderReplayMessages(id);
  check(10, 18);

  const before = session(id).providerReplay;
  request.mockResolvedValueOnce(failure("offline"));
  expect(await actions.loadNewerReplayMessages(id)).toBe(false);
  const failed = session(id).providerReplay;
  if (before?.kind !== "loaded" || failed?.kind !== "loaded") throw new Error("Missing history");

  expect(failed.history).toBe(before.history);
  expect(failed.retry).toBe("newer");
  actions.refreshProviderThreadSession(id);
  await expect.poll(() => session(id).providerReplay?.error).toBeNull();
  check(12, 20);
  expect(request.mock.calls.slice(-2).map(([args]) => args.cursor)).toEqual(["20", "20"]);
});
