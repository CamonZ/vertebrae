import { vi } from "vitest";
import { listeners } from "./dictationBindings";
import { chatCatalogWithAgents } from "./localChatCatalog";

/** Must not import the bindings it stands in for. */

export interface Call { command: string; args: unknown[] }

/** Every desktop command in order, whichever part of the app gave it. */
export const calls: Call[] = [];

/** Commands that a test answers itself. */
export const answers: Record<string, ((...args: never[]) => unknown) | undefined> = {};

const catalog = () => {
  const chats = chatCatalogWithAgents();
  for (const entry of [...chats.harnesses, ...chats.providers]) {
    if (entry.harness === "codex") Object.assign(entry, { available: true, unavailable_reason: null });
  }
  return chats;
};

const data: Record<string, unknown> = {
  getCurrentProjectPath: "/test/project",
  getCurrentProject: "test-project",
  getSupportedLocalChatHarnesses: catalog(),
  getLocalFileRoots: ["/test/project"],
  prewarmLocalChatSession: true,
  inferLocalChatSessionTitle: { title: "Title", confidence: 0.9, sufficient_signal: true },
  getTaskExecutions: [],
  loadLocalChatSessionIndex: [],
  loadLocalChatQueues: [],
};

/** For `vi.mock("../bindings")`. Knows every command and records its use. */
export function providerBindings() {
  const functions = new Map<string, unknown>();
  const command = (name: string) => vi.fn((...args: unknown[]) => {
    calls.push({ command: name, args });
    const answer = answers[name] as ((...args: unknown[]) => unknown) | undefined;
    return answer ? answer(...args) : Promise.resolve({ status: "ok", data: data[name] ?? null });
  });
  const commands = new Proxy({}, {
    get(_, name) {
      if (typeof name !== "string") return undefined;
      if (!functions.has(name)) functions.set(name, command(name));
      return functions.get(name);
    },
  });
  const quiet = { listen: () => Promise.resolve(() => undefined) };
  const events = new Proxy({}, {
    get: (_, name) => name !== "dictationEvent" ? quiet : {
      listen: (listener: Parameters<typeof listeners.add>[0]) => {
        listeners.add(listener);
        return Promise.resolve(() => { listeners.delete(listener); });
      },
    },
  });
  return { commands, events };
}

const DICTATION = ["startDictation", "stopDictation", "cancelDictation"];
/** Drafts are saved on this computer. */
const SAVES = ["saveChatDraft", "clearChatDraft"];
const MESSAGES = ["createLocalChatSession", "sendLocalChatMessage", "submitLocalChatMessage", "steerLocalChatTurn"];

export const dictationCommands = () => calls.map(({ command }) => command).filter((command) => DICTATION.includes(command));
/** The regular look at the daemon's queue for this chat. */
const looksAtQueue = ({ command, args }: Call) => command === "localChatDeliveryQueue" && args[1] === "Inspect";
/** The picture of the voice, which changes nothing. */
const looksAtVoice = ({ command }: Call) => command === "dictationVoice";
/** Whatever is neither dictation nor kept on this computer, so anything a provider could notice. */
export const otherCommands = () => calls
  .filter((call) => !DICTATION.includes(call.command) && !SAVES.includes(call.command) && !looksAtQueue(call) && !looksAtVoice(call))
  .map(({ command }) => command);
/** What providers were asked, with the text. */
export const messages = () => calls.filter(({ command }) => MESSAGES.includes(command)).map(({ command, args }) => ({
  command,
  text: command === "createLocalChatSession" ? (args[0] as { initial_prompt: string | null }).initial_prompt : args[command === "submitLocalChatMessage" ? 2 : 1],
}));
