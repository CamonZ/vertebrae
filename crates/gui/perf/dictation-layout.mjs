// Checks where everything is in the real chat panel during a dictation, with
// scripted service events and a clock that moves only when told to.
//
//   bun perf/dictation-layout.mjs                  check
//   bun perf/dictation-layout.mjs --pictures <dir> save each state in both themes instead
//
// The narrow panel is the smallest the app allows. Needs Chrome; set CHROME to
// its path outside macOS.
import { mkdirSync, writeFileSync } from "node:fs";
import path from "node:path";
import { withPages } from "./chrome-page.mjs";

const WIDTHS = [320, 760];
const DRAFTS = {
  empty: "",
  populated: "Please check this:",
  multiline: "Please check these before the release:\n- the timer\n- the cancel control\n- how the draft wraps when it is long",
};
const SHORT = "Remind me to call Maya";
const LONG = "Remind me to call Maya tomorrow morning, then send her the notes from the design review and ask whether the "
  + "new recording controls are easy to find while the words are still arriving.";
/** What a provider could notice. */
const SENDS = /create_local_chat_session|send_local_chat|steer_local_chat/;
/** The smallest side of a control that is easy to click. */
const TARGET = 28;

const asked = process.argv.indexOf("--pictures");
const pictures = asked < 0 ? null : path.resolve(process.argv[asked + 1] ?? "../../test-output/dictation-layout");
if (pictures) mkdirSync(pictures, { recursive: true });

/** Runs in the page. Every place is relative to the composer. */
const measure = () => {
  const shell = document.querySelector("[data-testid=chat-input-shell]");
  const origin = shell.getBoundingClientRect();
  const place = ({ left, top, right, bottom }) => ({
    left: left - origin.left, top: top - origin.top, right: right - origin.left, bottom: bottom - origin.top,
  });
  const boxOf = (selector) => {
    const element = shell.querySelector(selector);
    return element && place(element.getBoundingClientRect());
  };
  const inkOf = (selector) => {
    const element = shell.querySelector(selector);
    if (!element) return null;
    const range = document.createRange();
    range.selectNodeContents(element);
    return place(range.getBoundingClientRect());
  };
  const reaches = (selector) => {
    const element = shell.querySelector(selector);
    if (!element) return false;
    const { left, top, width, height } = element.getBoundingClientRect();
    return element.contains(document.elementFromPoint(left + width / 2, top + height / 2));
  };
  const input = shell.querySelector("textarea");
  const region = shell.querySelector("[data-testid=dictation-preview]");
  const seen = region?.getBoundingClientRect();
  const words = [...(region?.querySelectorAll("[data-word], .hc-dictation-hint") ?? [])]
    .flatMap((word) => [...word.getClientRects()])
    .filter(({ top, bottom }) => bottom > seen.top + 1 && top < seen.bottom - 1)
    .map(place);
  return {
    shell: place(origin),
    at: { left: origin.left, bottom: origin.bottom },
    input: place(input.getBoundingClientRect()),
    draft: input.value,
    footer: place([...shell.children].at(-1).getBoundingClientRect()),
    words,
    clock: shell.querySelector("[role=timer]")?.textContent ?? null,
    time: inkOf(".hc-dictation-time"),
    dot: boxOf(".hc-dictation-dot"),
    digits: inkOf("[role=timer]"),
    state: boxOf(".hc-dictation-state"),
    meter: boxOf(".hc-dictation-meter"),
    cancel: boxOf(".hc-dictation-cancel"),
    stop: boxOf(".hc-dictation-stop"),
    reachable: { cancel: reaches(".hc-dictation-cancel"), stop: reaches(".hc-dictation-stop") },
    scrolls: [shell, shell.querySelector(".hc-dictation-stage"), input, document.documentElement]
      .some((element) => element && element.scrollWidth > element.clientWidth),
    focused: document.activeElement === input,
    caret: [input.selectionStart, input.selectionEnd],
  };
};

const overlap = (a, b) =>
  Math.min(a.right, b.right) - Math.max(a.left, b.left) > 0.5 && Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top) > 0.5;
const inside = (a, b) => a.left >= b.left && a.top >= b.top && a.right <= b.right && a.bottom <= b.bottom;
const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);
const CONTROLS = ["time", "state", "meter", "cancel", "stop"];

/** What is wrong with one state on its own. */
function faultsOf(seen) {
  const faults = [];
  const controls = CONTROLS.filter((name) => seen[name]).map((name) => [name, seen[name]]);
  for (const name of ["time", "cancel", "stop"]) if (!seen[name]) faults.push(`${name} is missing`);
  if (seen.scrolls) faults.push("something scrolls sideways");
  // An empty draft shares its place with the words, so only its caret counts.
  const { left, top } = seen.input;
  const draft = seen.draft ? seen.input : { left: left + 11, right: left + 14, top: top + 8, bottom: top + 32 };
  controls.forEach(([name, box], index) => {
    if (!inside(box, seen.shell)) faults.push(`${name} is outside the composer`);
    if (overlap(box, seen.footer)) faults.push(`${name} covers the footer`);
    if (overlap(box, draft)) faults.push(`${name} covers the draft`);
    if (seen.words.some((word) => overlap(box, word))) faults.push(`${name} covers the words`);
    for (const [other, its] of controls.slice(index + 1)) if (overlap(box, its)) faults.push(`${name} covers ${other}`);
  });
  if (seen.draft && seen.words.some((word) => overlap(word, draft))) faults.push("the words cover the draft");
  for (const name of ["cancel", "stop"]) {
    const box = seen[name];
    if (box && Math.min(box.right - box.left, box.bottom - box.top) < TARGET) faults.push(`${name} is small`);
    if (box && name === "cancel" && !seen.reachable.cancel) faults.push("cancel is behind something");
    if (box && name === "stop" && !seen.reachable.stop) faults.push("stop is behind something");
  }
  return faults;
}

const failures = [];
let checks = 0;

/** The two halves run side by side, each in a browser of its own. */
const run = ({ widths = [], themes = [] }) => async ({ base, send, evaluate }) => {
  const until = async (expression, what) => {
    const met = await evaluate(`new Promise((resolve) => {
      const started = performance.now();
      const look = () => {
        if (${expression}) resolve(true);
        else if (performance.now() - started > 15000) resolve(false);
        else setTimeout(look, 20);
      };
      look();
    })`);
    if (!met) throw new Error(`never happened: ${what ?? expression}`);
  };
  const look = async () => {
    await evaluate("new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(() => resolve())))");
    return evaluate(`(${measure})()`);
  };
  const emit = (update) => evaluate(`fixture.emit(${JSON.stringify(update)})`);
  const status = (value) => emit({ type: "status", status: value });
  const partial = async (text) => {
    await emit({ type: "partial", text });
    await until(`document.querySelector("[data-testid=dictation-preview]").textContent.trim() === ${JSON.stringify(text)}`);
  };
  const click = async (selector) => {
    const { x, y } = await evaluate(`(() => {
      const { left, top, width, height } = document.querySelector(${JSON.stringify(selector)}).getBoundingClientRect();
      return { x: left + width / 2, y: top + height / 2 };
    })()`);
    for (const type of ["mousePressed", "mouseReleased"])
      await send("Input.dispatchMouseEvent", { type, x, y, button: "left", clickCount: 1 });
  };
  const press = async (key, code = key, text) => {
    const windowsVirtualKeyCode = { Escape: 27, Tab: 9, Enter: 13 }[key];
    await send("Input.dispatchKeyEvent", { type: "keyDown", key, code, windowsVirtualKeyCode, ...(text ? { text } : {}) });
    await send("Input.dispatchKeyEvent", { type: "keyUp", key, code, windowsVirtualKeyCode });
  };
  const start = async () => {
    const before = await evaluate(`fixture.commands.filter((name) => name === "start_dictation").length`);
    await click("[aria-label=Dictate]");
    await until(`fixture.commands.filter((name) => name === "start_dictation").length > ${before}`, "the start");
  };
  const record = async () => {
    await start();
    await status("recording");
    await until(`document.querySelector("[data-phase=recording]")`);
  };
  const ended = () => until(`!document.querySelector(".hc-dictation-stage")`, "the end of the dictation");
  const count = (command) => evaluate(`fixture.commands.filter((name) => name === "${command}").length`);
  const open = async ({ width, draft, theme = "dark", still = false }) => {
    await send("Emulation.setEmulatedMedia", {
      features: [{ name: "prefers-reduced-motion", value: still ? "reduce" : "no-preference" }],
    });
    const address = new URLSearchParams({ width, draft: DRAFTS[draft], theme });
    await send("Page.navigate", { url: `${base}/dictation-layout.html?${address}` });
    // Asked from here, because the page goes away while it loads and when Vite finds a dependency.
    const ready = `!!window.fixture && !!document.querySelector("[data-testid=local-chat-composer]")
      && document.getAnimations().every(({ playState, effect }) => playState !== "running" || effect.getTiming().iterations === Infinity)`;
    const started = Date.now();
    for (let calm = 0; calm < 3;) {
      if (Date.now() - started > 60_000) throw new Error("the chat panel did not open");
      calm = (await evaluate(ready).catch(() => false)) ? calm + 1 : 0;
      await new Promise((resolve) => { setTimeout(resolve, 50); });
    }
    await evaluate(`document.fonts.ready.then(() => {
      const input = document.querySelector("[data-testid=local-chat-composer]");
      input.focus();
      input.setSelectionRange(input.value.length, input.value.length);
    })`);
  };

  for (const width of widths) for (const draft of Object.keys(DRAFTS)) for (const still of [false, true]) {
    const name = `${width}px, ${draft} draft${still ? ", reduced motion" : ""}`;
    const check = (fine, what) => {
      checks++;
      if (!fine) failures.push(`${name}: ${what}`);
    };
    const state = async (moment) => {
      const seen = await look();
      const faults = faultsOf(seen);
      check(faults.length === 0, `${moment}: ${faults.join(", ")}`);
      return seen;
    };
    /** Nothing but the texts of the clock and the state may differ. */
    const steady = (before, after, what, parts) => {
      for (const part of parts) check(same(before[part], after[part]), `${what} moves ${part}`);
    };
    const AROUND = ["at", "shell", "input", "footer", "cancel", "stop"];

    await open({ width, draft, still });
    const idle = await look();
    check(idle.input.right - idle.input.left <= width, "the panel has another width");

    await start();
    const starting = await state("starting");
    await status("recording");
    await until(`document.querySelector("[data-phase=recording]")`);
    const listening = await state("listening");
    steady(starting, listening, "the open microphone", [...AROUND, "digits"]);

    await partial(SHORT);
    await evaluate("fixture.pass(599)");
    await until(`document.querySelector("[role=timer]").textContent === "9:59"`);
    const nine = await state("9:59");
    await evaluate("fixture.pass(1)");
    await until(`document.querySelector("[role=timer]").textContent === "10:00"`);
    const ten = await state("10:00");
    steady(listening, nine, "a short preview", AROUND);
    steady(nine, ten, "10:00", [...AROUND, "words"]);
    check(nine.digits.right === ten.digits.right && same(nine.dot, ten.dot), "10:00 moves the time");

    await partial(LONG);
    const wrapped = await state("wrapping");
    check(new Set(wrapped.words.map(({ top }) => top)).size > 1, "the long preview did not wrap");
    await click(".hc-dictation-stop");
    await until(`fixture.commands.includes("stop_dictation")`, "the stop");
    await status("transcribing");
    await until(`document.querySelector("[data-phase=transcribing]")`);
    const transcribing = await state("transcribing");
    steady(wrapped, transcribing, "transcribing", [...AROUND, "words", "digits"]);

    await emit({ type: "final", text: LONG });
    await ended();
    const said = DRAFTS[draft] ? `${DRAFTS[draft]} ${LONG}` : LONG;
    const done = await look();
    check(done.draft === said && (await evaluate("fixture.draft()")) === said, `the draft became ${JSON.stringify(done.draft)}`);
    check(done.focused && same(done.caret, [said.length, said.length]), "the caret is not after the transcript");
    check(same(done.footer.bottom - done.footer.top, idle.footer.bottom - idle.footer.top) && !done.scrolls, "idle looks different");

    for (const way of ["cancel", "Escape"]) {
      const cancelled = await count("cancel_dictation");
      await record();
      await partial("never mind");
      await send("Input.insertText", { text: "!" });
      const typed = await evaluate("fixture.draft()");
      if (way === "Escape") await press("Escape");
      else await click(".hc-dictation-cancel");
      await ended();
      await until(`fixture.commands.filter((name) => name === "cancel_dictation").length > ${cancelled}`, "the cancellation");
      const left = await look();
      check(typed.endsWith("!") && left.draft === typed, `${way} changed the draft`);
      check(left.focused, `${way} lost the focus`);
      check(await evaluate(`!!document.querySelector("[data-testid=chat-window-manager]:not(.is-closing)")`), `${way} closed the chat`);
    }

    await record();
    const labels = [];
    for (let step = 0; step < 2; step++) {
      await press("Tab");
      labels.push(await evaluate("document.activeElement.getAttribute('aria-label')"));
    }
    check(same(labels, ["Cancel dictation", "Stop dictation"]), `Tab reaches ${labels.join(", ")}`);
    if (labels[1] === "Stop dictation") {
      const stops = await count("stop_dictation");
      await press("Enter", "Enter", "\r");
      check((await count("stop_dictation")) === stops + 1 && (await look()).focused, "Enter on Stop does not stop");
    }
    const sent = (await evaluate("fixture.commands")).filter((command) => SENDS.test(command));
    check(sent.length === 0, `sent ${sent.join(", ")}`);
  }

  for (const theme of themes) for (const width of WIDTHS) for (const draft of Object.keys(DRAFTS)) {
    await open({ width, draft, theme });
    const shoot = async (moment, wait = 250) => {
      await evaluate(`new Promise((resolve) => setTimeout(resolve, ${wait}))`);
      const clip = await evaluate(`(() => {
        const { x, y, width, height } = document.querySelector(".hc-foot").getBoundingClientRect();
        return { x, y, width, height, scale: 1 };
      })()`);
      const { data } = await send("Page.captureScreenshot", { format: "png", clip });
      writeFileSync(path.join(pictures, `${theme}-${width}-${draft}-${moment}.png`), Buffer.from(data, "base64"));
    };
    await shoot("1-idle");
    await start();
    await shoot("2-starting");
    await status("recording");
    await shoot("3-listening");
    await partial(LONG);
    await evaluate("fixture.pass(600)");
    // The words finish forming.
    await shoot("4-wrapping", 1800);
    await status("transcribing");
    await shoot("5-transcribing");
    await emit({ type: "final", text: LONG });
    await ended();
    await shoot("6-idle");
  }
};

const broken = await withPages(pictures
  ? ["dark", "light"].map((theme) => run({ themes: [theme] }))
  : WIDTHS.map((width) => run({ widths: [width] })));
if (pictures) {
  console.log(`saved the pictures in ${pictures}`);
} else {
  for (const failure of failures) console.error(`FAILED ${failure}`);
  console.log(`${checks - failures.length} of ${checks} layout checks passed`);
}
process.exit(failures.length || broken ? 1 : 0);
