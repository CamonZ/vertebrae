import { spawn, type ChildProcessWithoutNullStreams } from "node:child_process";
import { mkdtempSync, readdirSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import type { DictationEvent } from "../bindings";

/** Must not import the bindings it stands in for. */

/** Set by scripts/verify-dictation.py, which builds the program and checks the model. */
export interface ReplaySetup {
  /** The command that runs crates/dictation/examples/replay.rs without a network. */
  command: string[];
  /** A WAV file for each name that the test uses. */
  recordings: Record<string, string>;
}

export function replaySetup(): ReplaySetup | null {
  const setup = process.env.VTB_DICTATION_REPLAY;
  return setup ? (JSON.parse(setup) as ReplaySetup) : null;
}

type Answer = { status: "ok"; data: null } | { status: "error"; error: unknown };
type Line = { event: DictationEvent } | { id: number; result: Answer };

/** The production dictation service in a process of its own, hearing recordings. */
export class DictationReplay {
  readonly events: DictationEvent[] = [];
  log = "";
  private readonly home = mkdtempSync(join(tmpdir(), "vtb-dictation-"));
  private readonly process: ChildProcessWithoutNullStreams;
  private readonly waiting = new Map<number, (answer: Answer) => void>();
  private requests = 0;

  constructor(private readonly setup: ReplaySetup, publish: (event: DictationEvent) => void) {
    const [program, ...args] = setup.command;
    if (!program) throw new Error("no replay command");
    this.process = spawn(program, args, { cwd: this.home, env: { HOME: this.home, TMPDIR: this.home } });
    this.process.stderr.on("data", (text: Buffer) => { this.log += text.toString(); });
    createInterface({ input: this.process.stdout }).on("line", (text) => {
      const line = JSON.parse(text) as Line;
      if ("event" in line) {
        this.events.push(line.event);
        publish(line.event);
      } else {
        this.waiting.get(line.id)?.(line.result);
        this.waiting.delete(line.id);
      }
    });
    const gone = (reason: string) => {
      const error = new Error(`The replay ended: ${reason}\n${this.log}`);
      for (const answer of this.waiting.values()) answer({ status: "error", error });
      this.waiting.clear();
    };
    this.process.on("error", (error) => { gone(error.message); });
    this.process.on("exit", (code) => { gone(`exit ${String(code)}`); });
  }

  private request(command: string, fields: Record<string, unknown> = {}) {
    const id = ++this.requests;
    return new Promise<Answer>((resolve) => {
      this.waiting.set(id, resolve);
      this.process.stdin.write(`${JSON.stringify({ id, command, ...fields })}\n`);
    });
  }

  private async require(command: string, fields?: Record<string, unknown>) {
    const answer = await this.request(command, fields);
    if (answer.status === "error") throw new Error(`${command}: ${JSON.stringify(answer.error)}\n${this.log}`);
  }

  /** What the next sessions hear. */
  load(recording: string) {
    const wav = this.setup.recordings[recording];
    if (!wav) throw new Error(`no recording ${recording}`);
    return this.require("load", { wav });
  }

  heard() { return this.require("played"); }
  allowMicrophone(access: boolean) { return this.require("allow", { access }); }

  readonly start = (session: string) => this.request("start", { session });
  readonly stop = (session: string) => this.request("stop", { session });
  readonly cancel = (session: string) => this.request("cancel", { session });

  /** The files it left in its home, temporary and working folder. */
  files() { return readdirSync(this.home, { recursive: true }); }

  async close() {
    const exited = new Promise((resolve) => { this.process.once("exit", resolve); });
    this.process.stdin.end();
    await exited;
    rmSync(this.home, { recursive: true });
  }
}
