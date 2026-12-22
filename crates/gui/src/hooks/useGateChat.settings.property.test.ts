import { renderHook, waitFor } from "@testing-library/react";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { beforeEach, expect, it, vi } from "vitest";
import type { CreateLocalChatSessionInput, LocalChatHarnessCatalog, PermissionMode } from "../bindings";
import { chatSettings } from "../chat/chatSettings";
import { modelLabel, providerLabel } from "../components/ChatWindow/chatHelpers";
import { useChatCatalog, useChatPreferences } from "../query/localChatHarnesses";
import { clearPersistedLocalChatSessions, persistLastUsedLocalChatModelId } from "../query/localChatPersistence";
import { queryClient } from "../query/queryClient";
import { lookupChat, useChatStore } from "../stores/chatStore";
import { withBuiltinProviders } from "../test/localChatCatalog";
import { required } from "../test/required";
import { useLocalChatDefaultsStore } from "../utils/localChatDefaults";
import type { HumanInputGateContext } from "../utils/humanInputGate";
import { resolveGateInChat } from "./useGateChat";

const mocks = vi.hoisted(() => ({
  getCurrentProjectPath: vi.fn(),
  createLocalChatSession: vi.fn(),
  getHumanInputDraft: vi.fn(),
  getSupportedLocalChatHarnesses: vi.fn(),
  getTask: vi.fn(),
  inferLocalChatSessionTitle: vi.fn(),
}));

vi.mock("../bindings", () => ({ commands: mocks, events: {} }));

const PROVIDERS = { claude: "anthropic", codex: "openai" } as const;
const MODELS = { claude: ["sonnet", "opus"], codex: ["gpt-a", "gpt-b"] } as const;
const MODES: PermissionMode[] = ["default", "auto", "bypassPermissions"];

const gate = {
  run: { id: "run-1", task_id: "task-1", project_id: "" },
  execution: { step_id: "approval-id", id: "exec-1" },
  stepName: "approve",
  question: "Ship it?",
  outputSchema: null,
  artifact: "approval",
  attempt: 1,
} as HumanInputGateContext;

const options = (ids: readonly string[]) => ids.map((id) => ({ id, label: id.toUpperCase() }));

function drawCatalog(tc: hegel.TestCase): LocalChatHarnessCatalog {
  const harness = (kind: "claude" | "codex", available: boolean) => ({
    harness: kind,
    label: kind,
    available,
    unavailable_reason: available ? null : "missing",
    default_model_id: MODELS[kind][0],
    models: options(MODELS[kind]).map((model) => ({
      ...model,
      supported_reasoning_effort_ids: tc.draw(gs.booleans()) ? ["low", "high"] : ["low"],
      supported_speed_tier_ids: tc.draw(gs.booleans()) ? ["default", "fast"] : ["default"],
      supports_personality: tc.draw(gs.booleans()),
    })),
    reasoning_efforts: options(["low", "high"]),
    speed_tiers: options(["default", "fast"]),
    personality_options: options(["none", "friendly"]),
    permission_modes: MODES.map((id) => ({ id, label: id, is_default: id === "default" })),
    supports_resume: true,
  });

  const unavailable = tc.draw(gs.sampledFrom([null, "claude", "codex"] as const));
  return withBuiltinProviders({
    default_harness: "claude",
    harnesses: [harness("claude", unavailable !== "claude"), harness("codex", unavailable !== "codex")],
  });
}

function drawDefaults(tc: hegel.TestCase) {
  const maybe = <T>(values: readonly T[]) => tc.draw(gs.sampledFrom([undefined, ...values]));
  const preferred = maybe(["claude", "codex"] as const);
  const saved = (kind: "claude" | "codex") => ({
    modelId: maybe(MODELS[kind]),
    reasoningEffort: maybe(["low", "high", "retired"]),
    speedTier: maybe(["default", "fast"]),
    permissionMode: maybe(MODES),
    personality: maybe(["none", "friendly", "retired"]),
  });

  useLocalChatDefaultsStore.setState({
    defaultProvider: preferred ? { id: PROVIDERS[preferred], harness: preferred } : null,
    defaults: { anthropic: saved("claude"), openai: saved("codex") } as never,
  });
  const lastUsed = maybe([...MODELS.claude, ...MODELS.codex, "claude-retired"]);
  if (lastUsed) persistLastUsedLocalChatModelId(lastUsed);
}

function useShownSettings(id: string) {
  const session = useChatStore((s) => required(s.sessions[id]));
  const catalog = useChatCatalog(id, session, false);
  useChatPreferences(session, catalog);

  return { catalog, session };
}

function resetWorld() {
  vi.clearAllMocks();
  localStorage.clear();
  clearPersistedLocalChatSessions();
  queryClient.clear();
  useChatStore.setState(useChatStore.getInitialState());

  mocks.getCurrentProjectPath.mockResolvedValue({ status: "ok", data: "/repo" });
  mocks.createLocalChatSession.mockResolvedValue({ status: "ok" });
  mocks.getHumanInputDraft.mockResolvedValue({ status: "ok", data: null });
  mocks.getTask.mockResolvedValue({ status: "ok", data: { id: "task-1", title: "Ship", level: "ticket" } });
  mocks.inferLocalChatSessionTitle.mockResolvedValue({ status: "error", error: "unused" });
}

beforeEach(resetWorld);

const launched = () => required(mocks.createLocalChatSession.mock.calls[0])[0] as CreateLocalChatSessionInput;

const chosenValues = (settings: object) =>
  Object.fromEntries(Object.entries(settings).filter(([, value]) => value !== null && value !== undefined));

const launchSettings = (input: CreateLocalChatSessionInput) => chosenValues({
  harness: input.harness,
  providerId: input.provider_id,
  selectedModelId: input.model_id,
  selectedReasoningEffort: input.reasoning_effort,
  selectedSpeedTier: input.speed_tier,
  selectedPersonality: input.personality,
  permissionMode: input.permission_mode,
});

it("the first turn of a new gate chat runs with the settings its pane goes on to show", async () => {
  await hegel.testAsync(async (tc) => {
    resetWorld();
    const catalog = drawCatalog(tc);
    drawDefaults(tc);
    mocks.getSupportedLocalChatHarnesses.mockResolvedValue({ status: "ok", data: catalog });

    const { defaults, defaultProvider } = useLocalChatDefaultsStore.getState();
    const id = required(await resolveGateInChat(gate));
    const pane = renderHook(() => useShownSettings(id));

    try {
      await waitFor(() => { expect(pane.result.current.catalog.visibleHarness).not.toBeNull(); });
      const { session, catalog: shown } = pane.result.current;
      const input = launched();

      expect(launchSettings(input)).toEqual(chosenValues(chatSettings(session)));
      expect(input.permission_mode).toBe("bypassPermissions");
      expect(input.model_id).toBeTruthy();

      const preferred = catalog.providers.find(({ id: provider }) => provider === (defaultProvider?.id ?? "anthropic"));
      if (preferred?.available) expect(input.harness).toBe(preferred.harness);
      expect(providerLabel(shown)).toBe(input.harness === "claude" ? "Anthropic" : "OpenAI");

      const models = required(shown.visibleHarness).models;
      expect([input.model_id, ...models.filter(({ id: model }) => model === input.model_id).map(({ label }) => label)])
        .toContain(modelLabel(session, shown.visibleHarness));
      expect(useLocalChatDefaultsStore.getState().defaults).toBe(defaults);
    } finally {
      pane.unmount();
    }
  }, { testCases: 100 });
}, 30_000);

it("an ordinary new chat keeps the saved default permission mode, also when it follows a gate chat", async () => {
  await hegel.testAsync(async (tc) => {
    resetWorld();
    const catalog = drawCatalog(tc);
    drawDefaults(tc);
    mocks.getSupportedLocalChatHarnesses.mockResolvedValue({ status: "ok", data: catalog });

    const store = useChatStore.getState();
    const followsGate = tc.draw(gs.booleans());
    const id = followsGate
      ? required(store.clearConversation(required(await resolveGateInChat(gate))))
      : store.startFreshSessionInNewTab("New chat", "/repo");
    const pane = renderHook(() => useShownSettings(id));

    try {
      await waitFor(() => { expect(pane.result.current.catalog.visibleHarness).not.toBeNull(); });

      const { defaults } = useLocalChatDefaultsStore.getState();
      const provider = pane.result.current.catalog.selectedProviderId;
      expect(lookupChat(id)?.permissionMode).toBe(defaults[provider]?.permissionMode ?? "default");
    } finally {
      pane.unmount();
    }
  }, { testCases: 100 });
}, 30_000);

it.each([
  ["claude", "bypassPermissions"],
  ["codex", "bypassPermissions"],
  ["acp", "default"],
] as const)("opens a %s gate chat with %s when the provider catalogue cannot be loaded", async (harness, permission) => {
  mocks.getSupportedLocalChatHarnesses.mockResolvedValue({ status: "error", error: "down" });
  useLocalChatDefaultsStore.setState({ defaultProvider: { id: `custom-${harness}`, harness }, defaults: {} });

  expect(await resolveGateInChat(gate)).not.toBeNull();
  expect(launched()).toMatchObject({ harness, provider_id: `custom-${harness}`, permission_mode: permission });
});
