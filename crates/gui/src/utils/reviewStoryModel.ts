import type { DiscussionModel } from "../bindings";
import { loadHarnessCatalog } from "../query/localChatHarnesses";
import { usePreferencesStore } from "../stores/preferencesStore";
import { resolveDiscussionModel } from "./inlineDiscussionModel";
import { resolveDefaultProvider, useLocalChatDefaultsStore } from "./localChatDefaults";

/**
 * The model that writes review stories: the one chosen for inline
 * discussions. A review has no conversation to follow, so "follow" means
 * what a new chat would start with. Throws what to do when there is none.
 */
export async function reviewStoryModel(): Promise<DiscussionModel> {
  const catalog = await loadHarnessCatalog();
  const { defaults, defaultProvider } = useLocalChatDefaultsStore.getState();
  const provider = resolveDefaultProvider(catalog, defaultProvider?.id);
  if (!provider) throw new Error("No chat provider is available. Set one up in Settings → Providers & Models.");

  const { modelId, reasoningEffort } = defaults[provider.id] ?? {};
  const choice = resolveDiscussionModel(usePreferencesStore.getState().inlineDiscussionPreference, catalog, {
    harness: provider.harness,
    providerId: provider.id,
    modelId: modelId ?? null,
    reasoningEffort: reasoningEffort ?? null,
  });
  if (choice.error !== null) throw new Error(choice.error);

  return {
    harness: choice.harness,
    providerId: choice.providerId,
    modelId: choice.modelId,
    reasoningEffort: choice.reasoningEffort,
  };
}
