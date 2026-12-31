import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { expect, it, vi } from "vitest";
import type { LocalDaemonStatus } from "../bindings";
import { queryClient } from "../query/queryClient";
import { createFakeMachine, FAKE_DAEMON_ID, readyMachine } from "../test/fakeMachine";
import type { Observation } from "../test/modelTrace";
import { required } from "../test/required";
import { act, cleanup, render } from "../test/test-utils";
import { registrationTarget } from "./machineChecklist";
import { useMachineSetup, type MachineSetup } from "./useMachineSetup";

const boundary = vi.hoisted(() => ({ commands: {} }));
vi.mock("../bindings", () => ({
  commands: new Proxy({}, { get: (_target, name) => Reflect.get(boundary.commands, name) as unknown }),
  events: {},
}));

const STEPS = ["Connect 1", "Connect 2", "Save", "SaveFails", "Check", "TryAgain", "Accept", "Reject"] as const;
type Step = (typeof STEPS)[number];

/** RegistrationRetry.cfg bound: how often a different token is saved. */
const CHANGES = 3;
const URL = "http://localhost:4000";
const REFUSED = { status: "error", error: { message: "refused" } };
const VERIFIED: LocalDaemonStatus = {
  enrollment: { state: "enrolled", daemon_id: FAKE_DAEMON_ID, endpoint: URL },
  check: { result: "verified", registered_name: "Computer" },
  computer_name: "Computer",
};

type Command = "save" | "check" | "register";
type Answer = (reply: unknown) => void;

/** Drives the production hook through RegistrationRetry.tla, answering each daemon command by hand. */
class ReconnectWorld {
  readonly trace: Observation[] = [];
  private readonly rules: Record<Step, { can: () => boolean; run: () => void }> = {
    "Connect 1": { can: () => this.canConnect(1), run: () => { this.connect(1); } },
    "Connect 2": { can: () => this.canConnect(2), run: () => { this.connect(2); } },
    Save: { can: () => this.waiting.has("save"), run: () => { this.save(); } },
    SaveFails: { can: () => this.waiting.has("save"), run: () => { this.answer("save", REFUSED); } },
    Check: { can: () => this.waiting.has("check"), run: () => { void this.check(); } },
    TryAgain: { can: () => this.canTryAgain(), run: () => { this.tryAgain(); } },
    Accept: { can: () => this.waiting.has("register"), run: () => { this.accept(); } },
    Reject: { can: () => this.waiting.has("register"), run: () => { this.answer("register", REFUSED); } },
  };
  private readonly machine = createFakeMachine({
    ...readyMachine(),
    backend: { url: URL, token: false },
    daemon: { endpoint: null, registrationError: null },
  });
  private readonly waiting = new Map<Command, Answer>();
  private setup: MachineSetup | null = null;
  private typed = 1;
  private sent = 1;
  private changed = 0;
  private tries = 0;
  private needless = false;
  private asking = false;
  private automaticCalls = 0;

  async start() {
    queryClient.clear();
    boundary.commands = {
      ...this.machine.commands,
      saveSacrumSettings: () => this.wait("save"),
      localDaemonStatus: () => this.wait("check"),
      registerLocalDaemon: () => this.register(),
    };
    const Checklist = () => {
      this.setup = useMachineSetup();
      return null;
    };
    render(<Checklist />);
    await this.settle();

    await this.perform(() => { this.hook.backend.connect(URL, "token-1"); });
    await this.perform(() => { this.save(); });
    this.trace.push({ state: { saved: 1, enrolled: 0 } });
    await this.perform(() => { void this.check(); });
    this.trace.push({ action: "Attempt", state: this.state() });
  }

  can(step: Step): boolean {
    return this.rules[step].can();
  }

  async run(step: Step) {
    const calls = this.automaticCalls;
    await this.perform(() => { this.rules[step].run(); });

    const row = step.startsWith("Connect") ? { action: "Connect", params: [this.typed] } : { action: step };
    if (this.automaticCalls === calls) this.trace.push({ ...row, state: this.state() });
    else this.trace.push(row, { action: "Attempt", state: this.state() });
  }

  get quiet() {
    const { connect, register } = this.state();
    return connect === "idle" && register === "idle";
  }

  /** What the ticket promises, counted at the command boundary. */
  expectPromises() {
    const { saved, enrolled, view } = this.state();
    expect(this.tries).toBeLessThanOrEqual(1);
    expect(this.needless).toBe(false);
    if (!this.quiet) return;

    expect(view).toBe(enrolled === saved ? "ready" : "missing");
    if (enrolled !== saved) expect(this.tries).toBe(1);
  }

  private get hook() {
    return required(this.setup);
  }

  private state() {
    const { snapshot, backend, daemon } = this.hook;
    const connecting = backend.connectActivity.status === "working";
    const registering = daemon.activity.status === "working";
    return {
      saved: tokenOf(this.machine.state.backend.account),
      enrolled: tokenOf(this.machine.state.daemon.account),
      connect: this.waiting.has("save") ? "saving" : connecting ? "checking" : "idle",
      register: this.waiting.has("register") ? "running" : registering ? "rechecking" : "idle",
      view: registrationTarget(snapshot) === null ? "ready" : "missing",
      tries: this.tries,
      needless: this.needless,
    };
  }

  private canConnect(token: number) {
    const { saved, connect } = this.state();
    return connect === "idle" && (token === saved || this.changed < CHANGES);
  }

  private connect(token: number) {
    this.typed = token;
    this.hook.backend.connect(URL, `token-${String(token)}`);
  }

  private canTryAgain() {
    const { register, view } = this.state();
    return register === "idle" && view === "missing" && this.hook.daemon.activity.status === "failed";
  }

  private tryAgain() {
    this.asking = true;
    this.hook.daemon.register();
  }

  private accept() {
    Object.assign(this.machine.state.daemon, { endpoint: URL, account: `token-${String(this.sent)}` });
    this.answer("register", { status: "ok", data: VERIFIED });
  }

  private save() {
    const token = `token-${String(this.typed)}`;
    const { account } = this.machine.state.backend;
    if (account !== undefined && account !== token) {
      this.changed += 1;
      this.tries = 0;
    }
    void this.machine.commands.saveSacrumSettings(URL, token).then((reply) => { this.answer("save", reply); });
  }

  private async check() {
    this.answer("check", await this.machine.commands.localDaemonStatus());
  }

  private register() {
    const { saved, enrolled } = this.state();
    this.sent = saved;
    if (!this.asking) {
      this.automaticCalls += 1;
      this.tries += 1;
      this.needless ||= enrolled === saved;
    }
    this.asking = false;
    return this.wait("register");
  }

  private wait(command: Command) {
    return new Promise((resolve) => { this.waiting.set(command, resolve); });
  }

  private answer(command: Command, reply: unknown) {
    const resolve = required(this.waiting.get(command));
    this.waiting.delete(command);
    resolve(reply);
  }

  private async perform(action: () => void) {
    await act(async () => {
      action();
      await this.settle();
    });
  }

  private async settle() {
    await act(async () => {
      for (let turn = 0; turn < 3; turn++) await new Promise((resolve) => { setTimeout(resolve, 0); });
    });
  }
}

const tokenOf = (account: string | undefined) => Number(account?.replace("token-", "") ?? 0);

const jsonl = (trace: readonly Observation[]) => `${trace.map((row) => JSON.stringify(row)).join("\n")}\n`;

const SCHEDULES: Record<string, Step[]> = {
  "corrected-token": ["Reject", "Connect 2", "Save", "Check", "Accept"],
  "same-token": ["Reject", "Connect 1", "Save", "Check", "TryAgain", "Reject"],
  "failed-save": ["Reject", "Connect 2", "SaveFails", "Connect 2", "Save", "Check", "Reject"],
  "token-replaced-while-registering": ["Connect 2", "Save", "Check", "Accept", "Check", "Accept"],
  "refused-after-token-replaced": ["Connect 2", "Save", "Check", "Reject", "Accept"],
  "accepted-during-recheck": ["Connect 2", "Save", "Accept", "Check", "Accept"],
  "back-to-the-registered-account": ["Accept", "Connect 2", "Save", "Check", "Reject", "Connect 1", "Save", "Check"],
};

it.each(Object.entries(SCHEDULES))("%s follows the model", async (name, schedule) => {
  const world = new ReconnectWorld();
  await world.start();
  for (const step of schedule) {
    expect(world.can(step), step).toBe(true);
    await world.run(step);
    world.expectPromises();
  }

  expect(world.quiet).toBe(true);
  await expect(jsonl(world.trace)).toMatchFileSnapshot(`./model/traces/${name}.jsonl`);
});

it("tries each new token once for any order of failures, reconnects and answers", async () => {
  await hegel.testAsync(async (tc) => {
    const world = new ReconnectWorld();
    const next = async (steps: readonly Step[]) => {
      await world.run(tc.draw(gs.sampledFrom(steps.filter((step) => world.can(step)))));
      world.expectPromises();
    };

    try {
      await world.start();
      const length = tc.draw(gs.integers({ minValue: 1, maxValue: 16 }));
      for (let index = 0; index < length; index++) await next(STEPS);
      while (!world.quiet) await next(["Save", "Check", "Accept", "Reject"]);
    } finally {
      cleanup();
    }
  }, { testCases: 200 });
}, 60_000);
