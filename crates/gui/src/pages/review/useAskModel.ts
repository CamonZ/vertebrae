import { useMemo } from "react";
import { useDiscussionModel } from "../../hooks/useDiscussionModel";
import type { DiscussionModel } from "../../utils/inlineDiscussionModel";
import {
  sessionProviderId,
  useLocalChatDefaultsStore,
} from "../../utils/localChatDefaults";
import { DEFAULT_LOCAL_CHAT_HARNESS } from "../../utils/localChatIndex";

/** What an ask runs on: the inline discussion choice, else what a new chat would. */
export function useAskModel(
  wanted: boolean,
  branch: string,
  checkedOut: boolean
): DiscussionModel {
  const { defaultProvider, defaults } = useLocalChatDefaultsStore();
  const harness = defaultProvider?.harness ?? DEFAULT_LOCAL_CHAT_HARNESS;
  const providerId = sessionProviderId({
    harness,
    providerId: defaultProvider?.id ?? null,
  });
  const { modelId, reasoningEffort, speedTier, personality } =
    defaults[providerId] ?? {};
  const model = useDiscussionModel(
    {
      harness,
      providerId,
      modelId: modelId ?? null,
      reasoningEffort: reasoningEffort ?? null,
      speedTier: speedTier ?? null,
      personality: personality ?? null,
    },
    wanted
  );

  return useMemo(() => {
    const refuse = (error: string): DiscussionModel => ({
      label: model.label,
      error,
      want: model.want,
      ready: () => Promise.resolve({ label: model.label, error }),
    });
    if (!checkedOut)
      return refuse(`${branch} is not checked out. Check it out to ask.`);
    if (model.error === null && model.harness === "acp")
      return refuse(
        "This provider cannot be kept from changing code. Open Settings → Diffs & code editor → Inline discussions to choose Claude or Codex."
      );
    return model;
  }, [model, branch, checkedOut]);
}
