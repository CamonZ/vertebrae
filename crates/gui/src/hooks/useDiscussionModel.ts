import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { commands, type LocalChatHarnessCatalog } from "../bindings";
import { useUIStore } from "../stores/uiStore";
import { useProviderSettingsStore } from "../stores/providerSettingsStore";
import {
  resolveDiscussionModel,
  type DiscussionModel,
  type DiscussionModelChoice,
  type MainDiscussionSelection,
} from "../utils/inlineDiscussionModel";

const CATALOG_FAILED =
  "Could not load providers. Check Settings → Providers & Models, then reopen this conversation.";

const LOADING: DiscussionModelChoice = {
  label: "Loading inline discussion model…",
  error: "Wait for the provider catalog to load before asking.",
  loading: true,
};

const CLOSED: DiscussionModelChoice = {
  label: "Inline discussion unavailable",
  error: "The conversation closed before the provider catalog loaded.",
};

const isLoading = (choice: DiscussionModelChoice) =>
  choice.error !== null && choice.loading === true;

type Waiter = (choice: DiscussionModelChoice) => void;

export function useDiscussionModel(
  main: MainDiscussionSelection,
  enabled: boolean
): DiscussionModel {
  const preference = useUIStore((state) => state.inlineDiscussionPreference);
  const revision = useProviderSettingsStore((state) => state.revision);

  const [wanted, setWanted] = useState(false);
  const [loaded, setLoaded] = useState<{
    revision: number;
    catalog?: LocalChatHarnessCatalog;
    error?: string;
  } | null>(null);

  useEffect(() => {
    if (!(enabled || wanted) || loaded?.revision === revision) return;

    let retired = false;
    const settle = (next: NonNullable<typeof loaded>) => {
      if (!retired) setLoaded(next);
    };

    void commands
      .getSupportedLocalChatHarnesses()
      .then(
        (result) =>
          result.status === "ok"
            ? { revision, catalog: result.data }
            : { revision, error: CATALOG_FAILED },
        () => ({ revision, error: CATALOG_FAILED })
      )
      .then(settle);

    return () => {
      retired = true;
    };
  }, [revision, enabled, wanted, loaded]);

  const {
    harness,
    providerId,
    modelId,
    reasoningEffort,
    speedTier,
    personality,
  } = main;

  const choice = useMemo((): DiscussionModelChoice => {
    if (!loaded || loaded.revision !== revision) return LOADING;

    if (!loaded.catalog)
      return {
        label: "Inline discussion unavailable",
        error:
          loaded.error ??
          "Could not load providers. Reopen this conversation to retry.",
      };

    const mainSelection = {
      harness,
      providerId,
      modelId,
      reasoningEffort,
      speedTier,
      personality,
    };

    return resolveDiscussionModel(preference, loaded.catalog, mainSelection);
  }, [
    loaded,
    revision,
    preference,
    harness,
    providerId,
    modelId,
    reasoningEffort,
    speedTier,
    personality,
  ]);

  const latest = useRef(choice);
  const waiting = useRef<Waiter[]>([]);

  useEffect(() => {
    latest.current = choice;
    if (isLoading(choice)) return;

    for (const settle of waiting.current.splice(0)) settle(choice);
  }, [choice]);

  useEffect(() => {
    const queue = waiting.current;

    return () => {
      for (const settle of queue.splice(0)) settle(CLOSED);
    };
  }, []);

  const want = useCallback(() => {
    setWanted(true);
  }, []);

  const ready = useCallback(() => {
    if (!isLoading(latest.current)) return Promise.resolve(latest.current);

    setWanted(true);
    return new Promise<DiscussionModelChoice>((resolve) => {
      waiting.current.push(resolve);
    });
  }, []);

  return useMemo(() => ({ ...choice, want, ready }), [choice, want, ready]);
}
