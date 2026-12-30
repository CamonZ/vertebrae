// Times real local chat submissions inside the development app.
// See "Chat message delivery" in README.md.
import { useChatStore, lookupChat } from "../src/stores/chatStore";
import { phaseOf } from "../src/chat/chatSession";

interface Plan {
  label: string;
  projectPath: string;
  harness: "claude" | "codex";
  model: string | null;
  /** New chats, each with a cold launch, a warm turn, a follow-up and a resume. */
  chats: number;
  /** Extra milliseconds before an operation reaches the daemon. */
  delay: Record<string, number>;
}
interface Call {
  op: string;
  start: number;
  end: number;
}
interface Sample {
  path: string;
  visible: number | null;
  accepted: number | null;
  checkout: number;
  provider: number;
  firstResponse: number | null;
  requests: string[];
}

const SERVER = "http://127.0.0.1:18431";
const TIMEOUT = 45_000;
const calls: Call[] = [];
let delay: Plan["delay"] = {};

const nativeFetch = window.fetch.bind(window);
window.fetch = async (input, init) => {
  const body =
    typeof init?.body === "string" && String(input).endsWith("/api/v1/rpc")
      ? (JSON.parse(init.body) as { op: string })
      : null;
  if (!body) return nativeFetch(input, init);
  const call = { op: body.op, start: performance.now(), end: Infinity };
  calls.push(call);
  const wait = delay[body.op];
  if (wait) await new Promise((done) => setTimeout(done, wait));
  try {
    return await nativeFetch(input, init);
  } finally {
    call.end = performance.now();
  }
};

const frame = () =>
  new Promise<number>((done) =>
    requestAnimationFrame(() => {
      const { port1, port2 } = new MessageChannel();
      port1.onmessage = () => {
        done(performance.now());
      };
      port2.postMessage(0);
    })
  );

async function until<T>(
  read: () => T | null | undefined | false,
  limit = TIMEOUT
): Promise<T | null> {
  const end = performance.now() + limit;
  for (;;) {
    const value = read();
    if (value) return value;
    if (performance.now() > end) return null;
    await frame();
  }
}

const composer = () =>
  document.querySelector<HTMLTextAreaElement>(
    '[data-testid="local-chat-composer"]:not(:disabled)'
  );
const shown = (text: string) => {
  const root = document.querySelector('[data-testid="main-conversation"]');
  const walker = root && document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
  while (walker?.nextNode())
    if (
      walker.currentNode.textContent?.includes(text) &&
      !walker.currentNode.parentElement?.closest("textarea")
    )
      return true;
  return false;
};
/** The agent echoes the prompt's unique tag, so another turn's reply never counts. */
const answeredWith = (id: string, tag: string) =>
  (lookupChat(id)?.messages ?? []).some(
    (m) => m.kind === "assistant" && m.text.includes(tag)
  );
const settled = (id: string) => {
  const session = lookupChat(id);
  return (
    !!session &&
    !phaseOf(session).turn &&
    ["idle", "error", "closed"].includes(phaseOf(session).kind)
  );
};

async function submit(
  id: string,
  path: string,
  tag: string,
  waitsForReply = true
): Promise<Sample> {
  const text = `Reply with only: ok ${tag}`;
  const input = await until(composer);
  if (!input) throw new Error(`No composer for ${path}`);
  Object.getOwnPropertyDescriptor(
    HTMLTextAreaElement.prototype,
    "value"
  )?.set?.call(input, text);
  input.dispatchEvent(new Event("input", { bubbles: true }));
  const ready = /^(Start session|Resume session|Send message|Queue message)$/;
  if (
    !(await until(() =>
      [
        ...document.querySelectorAll<HTMLButtonElement>(
          "button:not(:disabled)"
        ),
      ].some((b) => ready.test(b.ariaLabel ?? ""))
    ))
  )
    throw new Error(`The composer never accepted ${tag}`);
  const from = calls.length,
    start = performance.now();
  input.dispatchEvent(
    new KeyboardEvent("keydown", {
      key: "Enter",
      bubbles: true,
      cancelable: true,
    })
  );
  let visible: number | null = null;
  const seen = until(() => shown(text)).then((ok) => {
    visible = ok && performance.now() - start;
  });
  const answered = until(() => answeredWith(id, tag)).then(
    (ok) => ok && performance.now() - start
  );
  const delivery = await until(() =>
    calls
      .slice(from)
      .find(
        (c) =>
          [
            "create_local_chat_session",
            "send_local_chat_message",
            "submit_local_chat_message",
          ].includes(c.op) && c.end < Infinity
      )
  );
  await seen;
  // A send may join a check the window already started, so count from Enter.
  const checked = calls
    .filter(
      (c) =>
        c.op === "resolve_chat_checkout" &&
        c.end > start &&
        c.end <= (delivery?.start ?? 0)
    )
    .map((c) => c.end - start);
  const sample: Sample = {
    path,
    visible,
    accepted: delivery && delivery.end - start,
    checkout: Math.max(0, ...checked),
    provider: delivery ? delivery.end - delivery.start : 0,
    firstResponse: null,
    requests: calls
      .filter((c) => c.end > start && c.start < (delivery?.end ?? 0))
      .map(
        (c) =>
          `${c.op} ${String(Math.round(c.start - start))}+${String(Math.round(c.end - c.start))}`
      ),
  };
  // The next message may go out first; the reply fills this in when it comes.
  const filled = answered.then((ms) => {
    sample.firstResponse = ms;
  });
  if (waitsForReply) await filled;
  return sample;
}

async function run(plan: Plan) {
  delay = plan.delay;
  const samples: Sample[] = [];
  const store = useChatStore.getState;
  for (let n = 0; n < plan.chats; n++) {
    const tag = `${plan.label}-${Date.now().toString(36)}`;
    const id = store().startFreshSessionInNewTab(
      `Timing ${tag}`,
      plan.projectPath
    );
    store().setSessionHarness(id, plan.harness);
    if (plan.model) store().setSessionSelectedModel(id, plan.model);
    await frame();
    samples.push(await submit(id, "launch", `${tag}a`));
    await until(() => settled(id));
    samples.push(await submit(id, "idle", `${tag}b`, false));
    samples.push(await submit(id, "queued", `${tag}c`, false));
    if (!(await until(() => answeredWith(id, `${tag}c`))))
      throw new Error(`No reply to the queued message of ${tag}`);
    await until(() => settled(id));
    const backend = lookupChat(id)?.phase?.backend;
    if (backend) {
      const { commands } = await import("../src/bindings");
      await commands.closeLocalChatSession(backend);
      store().dispatch(id, {
        domain: "session",
        kind: "sessionClosed",
        closed: false,
        interrupt: false,
        timestamp: new Date().toISOString(),
      });
      samples.push(await submit(id, "resume", `${tag}d`));
      await until(() => settled(id));
      // Sessions left open slow the daemon down for every later chat.
      const resumed = lookupChat(id)?.phase?.backend;
      if (resumed) await commands.closeLocalChatSession(resumed);
    }
    await report(plan.label, samples, n + 1 === plan.chats);
  }
}

function quantile(values: number[], q: number) {
  const sorted = [...values].sort((a, b) => a - b);
  return Math.round(
    sorted[Math.max(0, Math.ceil(q * sorted.length) - 1)] ?? NaN
  );
}
function summary(samples: Sample[]) {
  const measures = [
    "visible",
    "accepted",
    "checkout",
    "provider",
    "firstResponse",
  ] as const;
  return Object.fromEntries(
    [...new Set(samples.map((s) => s.path))].map((path) => {
      const rows = samples.filter((s) => s.path === path);
      return [
        path,
        Object.fromEntries(
          measures.map((m) => {
            const values = rows
              .map((s) => s[m])
              .filter((v): v is number => v !== null);
            return [
              m,
              {
                n: values.length,
                p50: quantile(values, 0.5),
                p95: quantile(values, 0.95),
              },
            ];
          })
        ),
      ];
    })
  );
}
const report = (
  label: string,
  samples: Sample[],
  complete: boolean,
  error?: string
) =>
  nativeFetch(`${SERVER}/result`, {
    method: "POST",
    mode: "no-cors",
    body: JSON.stringify({
      page: `${location.href} ${String(performance.timeOrigin)}`,
      label,
      complete,
      error,
      summary: summary(samples),
      samples,
    }),
  });

async function poll() {
  for (;;) {
    const plan = await nativeFetch(`${SERVER}/plan`).then(
      (r) => (r.status === 200 ? (r.json() as Promise<Plan>) : null),
      () => null
    );
    if (plan)
      await run(plan).catch((error: unknown) =>
        report(plan.label, [], true, String(error))
      );
    await new Promise((done) => setTimeout(done, 1000));
  }
}
void poll();
