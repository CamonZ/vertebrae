import { required } from "../../test/required";
import { expect, it } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { parsePatch } from "../thread/toolChange/diffLineMapper";
import { captureCodeSelection, discussionTurn, isOutdated, SelectionDiscussions, languageOf, type CodeSelection } from "./selectionDiscussions";
import { createDiffComment } from "../thread/toolChange/diffComments";
import { formatTextCommentsForReply } from "./assistantTextComments";

const fixtures = [
  {
    patch: "diff --git a/src/a.ts b/src/a.ts\n--- a/src/a.ts\n+++ b/src/a.ts\n@@ -4,2 +4,3 @@\n keep\n-old\n+new\n+last\n",
    range: { start: 5, end: 6, side: "additions" as const },
    expected: { path: "src/a.ts", side: "new", startLine: 5, endLine: 6, code: "new\nlast" },
  },
  {
    patch: "diff --git a/old.ts b/renamed.ts\nrename from old.ts\nrename to renamed.ts\n--- a/old.ts\n+++ b/renamed.ts\n@@ -9 +9 @@\n-before\n+after\n",
    range: { start: 9, end: 9, side: "additions" as const },
    expected: { path: "renamed.ts", side: "new", startLine: 9, endLine: 9, code: "after" },
  },
  {
    patch: "diff --git a/gone.ts b/gone.ts\ndeleted file mode 100644\n--- a/gone.ts\n+++ /dev/null\n@@ -1,2 +0,0 @@\n-one\n-two\n",
    range: { start: 2, end: 1, side: "deletions" as const },
    expected: { path: "gone.ts", side: "old", startLine: 1, endLine: 2, code: "one\ntwo" },
  },
];
const capture = { originalBlobId: "blob", originalCommitId: "commit" };
const home = { kind: "worktree" as const, wholeBranch: true };
const anchor = (i = 0) => required(captureCodeSelection(required(parsePatch(required(fixtures[i]).patch)[0]), required(fixtures[i]).range, home));

const inFile = () => ({ ...anchor(), fullFile: { checkout: "/w", turn: null } });

function threadOn(selected: CodeSelection = anchor()) {
  const controller = new SelectionDiscussions();
  controller.select(selected);
  const id = controller.ask(selected, "thread", capture);
  return { controller, id, thread: () => required(controller.thread(id)) };
}

it("deduplicates identical selections and maps file languages without directory dot leaks", () => {
  const controller = new SelectionDiscussions();
  const selected = anchor();
  let pubs = 0;
  controller.subscribe(() => { pubs++; });
  controller.select(selected);
  controller.select({ ...selected, home: { ...selected.home } });
  expect(pubs).toBe(1);
  controller.select({ ...selected, startLine: 6 });
  expect(pubs).toBe(2);

  expect([languageOf("src/lib.rs"), languageOf("a.b/Makefile"), languageOf("LICENSE"), languageOf("config/.env"), languageOf("web/app.test.tsx")])
    .toEqual(["rs", "text", "text", "text", "tsx"]);
});

it.each(fixtures.map((f, i) => [i, f] as const))("captures exact outbound context (%i)", (index, fixture) => {
  const selected = anchor(index);
  expect(selected).toMatchObject(fixture.expected);
  const { thread } = threadOn(selected);
  const context = JSON.parse(required(required(discussionTurn(thread(), false, "Explain").payload.split("Context: ")[1]).split("\nQuestion:")[0]));
  expect(context).toEqual({ ...fixture.expected, outdated: false });

  const comment = required(createDiffComment({ id: "a", home, file: selected.file, span: selected, body: "" }));
  const msg = formatTextCommentsForReply([{ ...comment, selectionCode: selected.code }], "My question");
  expect(msg).toContain(`${fixture.expected.path}:${String(fixture.expected.startLine)}${fixture.expected.endLine === fixture.expected.startLine ? "" : `-${String(fixture.expected.endLine)}`} (${fixture.expected.side})`);
  for (const line of fixture.expected.code.split("\n")) if (line.trim()) expect(msg).toContain(line);
  expect(msg).not.toContain("Selected code snapshot");
});

it("sends anchor once, notes outdated once, and carries outdated flag on new conversations", () => {
  const { controller, id, thread } = threadOn(inFile());
  const payloads: string[] = [];
  const turn = (q: string) => { const n = discussionTurn(thread(), payloads.length > 0, q); controller.sent(id, "s1", n.notesOutdated); payloads.push(n.payload); };
  turn("Explain"); turn("More?");
  controller.applyMappings([{ threadId: id, status: "outdated", startLine: null, line: null }]);
  turn("Still ok?"); turn("Thanks");
  expect(payloads).toEqual([
    'Context: {"path":"src/a.ts","side":"new","startLine":5,"endLine":6,"code":"new\\nlast","outdated":false}\nQuestion: Explain',
    "More?",
    "Note: the selected code has changed since this discussion started, so the original snapshot may be outdated.\n\nStill ok?",
    "Thanks",
  ]);

  const fresh = threadOn(inFile());
  fresh.controller.applyMappings([{ threadId: fresh.id, status: "outdated", startLine: null, line: null }]);
  const next = discussionTurn(fresh.thread(), false, "Why?");
  fresh.controller.sent(fresh.id, "s2", next.notesOutdated);
  expect(next.payload).toContain('"outdated":true');
  expect(discussionTurn(fresh.thread(), true, "More").payload).toBe("More");
});

it("generated discussion state machine agrees with an independent observable model", () => {
  hegel.test((tc) => {
    const seq = tc.draw(gs.arrays(gs.integers({ minValue: 0, maxValue: 8 }), { minSize: 1, maxSize: 80 }));
    let controller = new SelectionDiscussions(), selected = false, active: number | null = null, ids: string[] = [];
    let facts: { outdated: boolean; start: number; unavailable: boolean; noted: boolean; session: string | null }[] = [];

    for (const op of seq) {
      if (op === 0) { controller.select(inFile()); selected = true; }
      if (op === 1 && selected) {
        ids.push(controller.ask(inFile(), String(ids.length), capture));
        facts.push({ outdated: false, start: 5, unavailable: false, noted: false, session: null });
        active = facts.length - 1;
      }
      if ((op === 2 || op === 3) && active !== null) {
        const f = required(facts[active]), cont = op === 2 && f.session !== null;
        const next = discussionTurn(required(controller.thread(required(ids[active]))), cont, "question");
        const session = cont ? required(f.session) : `session-${String(active)}`;
        controller.sent(required(ids[active]), session, next.notesOutdated);
        if (!cont) { expect(next.payload).toContain(`"outdated":${String(f.outdated)}`); f.noted ||= f.outdated; }
        else if (f.outdated && !f.noted) { expect(next.payload).toMatch(/^Note: .*\n\nquestion$/); f.noted = true; }
        else expect(next.payload).toBe("question");
        f.session = session;
      }
      if (op === 4 && facts.length) { active = 0; controller.reopen(required(ids[0])); }
      if (op === 5) { controller.reopen(null); active = null; }
      if (op === 6) {
        controller.select(null);
        controller.applyMappings(ids.map((threadId) => ({ threadId, status: "outdated", startLine: null, line: null })));
        selected = false; facts.forEach((f) => { f.outdated = true; f.unavailable = false; f.start = 5; });
      }
      if (op === 7) { controller = new SelectionDiscussions(); ids = []; facts = []; active = null; selected = false; }
      if (op === 8) {
        selected = false; controller.select(null);
        controller.applyMappings(ids.map((threadId, i) => i % 2 === 0 ? { threadId, status: "unavailable", startLine: null, line: null } : { threadId, status: "open", startLine: 9, line: 10 }));
        facts.forEach((f, i) => { f.unavailable = i % 2 === 0; if (!f.unavailable) { f.outdated = false; f.start = 9; } });
      }
      const state = controller.getSnapshot();
      expect(state.selection !== null).toBe(selected);
      expect(state.activeId).toBe(active === null ? null : ids[active]);
      expect(state.threads.map((t) => ({ code: t.anchor.code, outdated: isOutdated(t), start: t.anchor.startLine, unavailable: t.status.kind === "unavailable", noted: t.outdatedNoted, session: t.sessionId })))
        .toEqual(facts.map((f) => ({ code: "new\nlast", ...f })));
    }
  }, { seed: 0x8640ee9e });
});

it("drops a selection of the review's diff once its lines changed, and leaves its threads", () => {
  const { controller, id, thread } = threadOn();
  const files = (patch: string) => ({ wholeBranch: true, files: parsePatch(patch) });
  const { patch } = required(fixtures[0]);
  controller.reconcile(files(patch));
  expect(controller.getSnapshot().selection).not.toBeNull();
  controller.reconcile(files(patch.replace("+new", "+changed")));
  expect(controller.getSnapshot().selection).toBeNull();
  controller.applyMappings([{ threadId: id, status: "outdated", startLine: null, line: null }]);
  expect(thread().status).toEqual({ kind: "inline" });
});
