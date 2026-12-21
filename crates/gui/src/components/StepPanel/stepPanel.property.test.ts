import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { test } from "vitest";
import type { JsonValue, StepType } from "../../bindings";
import { agentConfigDraft, buildAgentConfig, HARNESS_AGENT_KEYS } from "./agentConfig";
import {
  createStepOptions,
  draftFromStep,
  draftProviderId,
  harnessesFor,
  isPersistable,
  newStepDraft,
  updateStepOptions,
  withProvider,
  type StepField,
} from "./stepDraft";
import { serverErrorField, serverFieldMessage } from "./serverErrors";
import { llmProviders, modelOptions, selectedProvider, system1Providers, type StepProvider } from "./stepProviders";
import { parseQuestions, questionsJson, questionsText, questionsValue, switchQuestionsMode } from "./structuredQuestions";
import { addTokens, splitTokens } from "./tokens";

import {
  check,
  created,
  drawAgent,
  drawDraft,
  drawQuestions,
  drawValidDraft,
  GRAPH,
  HARNESSES,
  same,
  shaped,
  storedStep,
  words,
} from "./stepDraft.testkit";

test("the question builder produces the same JSON as entering it raw", () => {
  hegel.test((tc) => {
    const list = drawQuestions(tc);
    const raw = questionsText(list);
    const parsed = parseQuestions(raw);

    check("list" in parsed, "builder output must parse back into the builder");
    if (!("list" in parsed)) return;

    check(same(questionsJson(parsed.list), questionsJson(list)), "raw → builder → JSON must equal the builder's JSON");
    check(same(questionsValue({ mode: "builder", list, raw: "" }), questionsValue({ mode: "raw", list: [], raw })), "builder and raw modes must submit the same questions");

    const toRaw = switchQuestionsMode({ mode: "builder", list, raw: "" });
    const back = "error" in toRaw ? toRaw : switchQuestionsMode(toRaw);
    check(!("error" in back) && same(questionsJson(back.list), questionsJson(list)), "toggling to JSON and back must keep every question");
  });
});

test("built agent configs carry only the harness's non-empty fields and survive a reload", () => {
  hegel.test((tc) => {
    const harness = tc.draw(gs.sampledFrom(HARNESSES));
    const { config, errors } = buildAgentConfig(drawAgent(tc), harness);
    const allowed: readonly string[] = HARNESS_AGENT_KEYS[harness];

    check(Object.keys(errors).length === 0, "generated values are all valid");
    check(Object.keys(config).every((key) => allowed.includes(key)), "no field outside the harness's table is sent");
    check(Object.values(config).every((value: JsonValue) => value !== "" && !(Array.isArray(value) && value.length === 0)), "empty values are omitted, never sent as blank or null");
    check(same(buildAgentConfig(agentConfigDraft(config), harness).config, config), "reloading a saved config must rebuild it unchanged");
  });
});

test("every step type round-trips from create, through a reload, to the same update", () => {
  hegel.test((tc) => {
    const draft = drawValidDraft(tc);
    const options = created(draft);
    const reloaded = draftFromStep(storedStep(options));
    const update = updateStepOptions(reloaded, storedStep(options), GRAPH);

    check(options.step_type === draft.type, "the created type is the drafted type");
    check(same(created(reloaded).config, options.config), "a reloaded step rebuilds the same config");
    check("options" in update && same(update.options.config ?? null, options.config), "saving a reloaded step sends the stored config");
    check("options" in update && update.options.transitions_to === null, "untouched transitions are not resent");
    check("options" in update && same(update.options.transition_sessions, {}), "untouched sessions are not resent");
    check((options.harness === null) === (draft.type === "execute"), "only execute steps go without a harness");
  });
});

const modelIds = gs.sampledFrom(["opus", "sonnet", "gpt-5", "qwen-coder", "jev-latest", "jev-acme", "default"]);

function drawProviders(tc: hegel.TestCase, type: "llm_inference" | "structured_inference"): StepProvider[] {
  const models = () => tc.draw(gs.arrays(modelIds, { minSize: 1, maxSize: 3, unique: true }));

  if (type === "structured_inference") {
    const custom = tc.draw(gs.arrays(gs.sampledFrom(["acme", "lab"]), { maxSize: 2, unique: true }));
    return system1Providers({ providers: custom.map((id) => ({ id, harness: "typesafe", models: models(), default_model: "" })) } as never);
  }

  const custom = tc.draw(gs.arrays(gs.sampledFrom<[string, "claude" | "codex" | "acp"]>([["lab", "codex"], ["proxy", "claude"], ["local:acp:gemini", "acp"]]), { maxSize: 3, unique: true }));
  const providers = custom.map(([id, harness]) => ({ id, label: id, harness, custom: true, available: tc.draw(gs.booleans()), unavailable_reason: null, models: models().map((model) => ({ id: model, label: model })), default_model_id: null }));
  const harnesses = (["claude", "codex"] as const).map((harness) => ({ harness, label: harness, available: true, unavailable_reason: null, default_model_id: null, models: models().map((model) => ({ id: model, label: model })), default_reasoning_effort: null, reasoning_efforts: [], supports_resume: true }));

  return llmProviders({ default_harness: "claude", default_provider: "anthropic", harnesses, providers } as never);
}

test("choosing a provider sets the harness, keeps the choice across a reload and offers only its models", () => {
  hegel.test((tc) => {
    const type = tc.draw(gs.sampledFrom<"llm_inference" | "structured_inference">(["llm_inference", "structured_inference"]));
    const providers = drawProviders(tc, type);
    const provider = tc.draw(gs.sampledFrom(providers));
    const drawn = drawValidDraft(tc, type);
    const draft = withProvider({ ...drawn, persist: false, model: tc.draw(modelIds), agent: { ...drawn.agent, model: tc.draw(modelIds) } }, provider);
    const model = type === "structured_inference" ? draft.model : draft.agent.model;

    check(draft.harness === provider.harness, "the harness is the provider's harness");
    check(harnessesFor(type).includes(provider.harness), "only providers the step type can run on are offered");
    check(selectedProvider(providers, draftProviderId(draft), draft.harness).id === provider.id, "the chosen provider is shown again after choosing it");
    check(model === "" || provider.models.some((option) => option.id === model) || model === provider.defaultModel, "a kept model belongs to the provider");
    check(modelOptions(provider, model, "Provider default").some((option) => option.value === model), "the model picker always offers the current model");
    check(type !== "llm_inference" || provider.models.every((option) => option.id !== "default"), "the chat catalog's harness-default sentinel is never offered as a model");

    const reloaded = draftFromStep(storedStep(created(draft)));
    check(selectedProvider(providers, draftProviderId(reloaded), reloaded.harness).id === provider.id, "a saved step reopens on its provider");
  });
});

test("artifact persistence is sent only for persistable types with a name and an output shape", () => {
  hegel.test((tc) => {
    const draft = drawDraft(tc);
    const built = createStepOptions(draft, "wf", 0, GRAPH);
    const wanted = isPersistable(draft.type) && draft.persist;

    if (wanted && !shaped(draft)) {
      check("errors" in built && built.errors.persistence !== undefined, "saving without an output shape is a persistence error");
      return;
    }

    const expected = wanted ? { artifact: { logical_name: draft.artifactName.trim() } } : null;
    check("options" in built && same(built.options.persistence_options, expected), "persistence matches the toggle and the trimmed name");
  });
});

test("server errors are keyed by the field their path names", () => {
  hegel.test((tc) => {
    const type = tc.draw(gs.sampledFrom<StepType>(["llm_inference", "structured_inference"]));
    const [token, field] = tc.draw(
      gs.sampledFrom<[string, StepField]>([
        ["context", "context"],
        ["output_schema", "output_schema"],
        ["questions", "questions"],
        ["persistence_options", "persistence"],
        ["system_prompt", "agent_config.system_prompt"],
        ["max_budget_usd", "agent_config.max_budget_usd"],
      ]),
    );
    const prefix = tc.draw(gs.sampledFrom(["config.", "$.", "agent_config.", ""]));
    const [detail, shown] = tc.draw(
      gs.sampledFrom([
        ["is invalid", "This field is invalid"],
        ["can't be blank", "This field can't be blank"],
        ["must be greater than or equal to 0", "This field must be greater than or equal to 0"],
        ["\"review\" is not declared", "\"review\" is not declared"],
        ["resume and fork are not supported for codex harness", "Resume and fork are not supported for codex harness"],
      ] as const),
    );
    const context = tc.draw(gs.sampledFrom(["", " (path: update_workflow_step)", ' (path: createStep) (extensions: {"trace_id":"abc"})']));

    check(serverErrorField(`${prefix}${token}: ${detail}`, newStepDraft(type)) === field, `${token} must map to ${field}`);
    check(serverFieldMessage(`${prefix}${token}: ${detail}${context}`, field) === shown, "field errors read as sentences without the server path or request context");
  });

  check(serverErrorField("config.model: can't be blank", newStepDraft("structured_inference")) === "model", "structured models are config fields");
  check(serverErrorField("agent_config.model: unknown", newStepDraft("llm_inference")) === "agent_config.model", "inference models are agent fields");
  check(serverErrorField("something went wrong", newStepDraft("llm_inference")) === null, "unknown messages stay form-level");
  check(serverFieldMessage("something went wrong", "name") === "something went wrong", "messages without a path stay whole");
});

test("token lists split on commas and newlines and never duplicate", () => {
  hegel.test((tc) => {
    const existing = tc.draw(gs.arrays(words, { maxSize: 3, unique: true }));
    const typed = tc.draw(gs.arrays(gs.sampledFrom(["Read", " Grep ", "", "Edit,Write", "a\nb"]), { maxSize: 4 })).join(",");
    const next = addTokens(existing, typed);

    check(new Set(next).size === next.length, "tokens are unique");
    check(existing.every((token, index) => next[index] === token), "existing tokens keep their order");
    check(splitTokens(typed).every((token) => next.includes(token)), "every typed token is added");
    check(next.every((token) => token === token.trim() && token !== ""), "tokens are trimmed and non-empty");
  });
});
