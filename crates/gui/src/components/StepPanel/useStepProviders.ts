import { useQuery } from "@tanstack/react-query";
import { commands, type StepType } from "../../bindings";
import { queryClient } from "../../query/queryClient";
import { isInference, llmProviders, system1Providers, type InferenceType, type StepProvider } from "./stepProviders";

async function okOrNull<T>(load: () => Promise<{ status: "ok"; data: T } | { status: "error" }>): Promise<T | null> {
  try {
    const result = await load();
    return result.status === "ok" ? result.data : null;
  } catch {
    return null;
  }
}

const LOADERS: Record<InferenceType, () => Promise<StepProvider[]>> = {
  llm_inference: async () => llmProviders(await okOrNull(() => commands.getSupportedLocalChatHarnesses())),
  structured_inference: async () => system1Providers(await okOrNull(() => commands.getSharedSettings())),
};

const FALLBACK: Record<InferenceType, StepProvider[]> = {
  llm_inference: llmProviders(null),
  structured_inference: system1Providers(null),
};

export function useStepProviders(type: StepType): readonly StepProvider[] {
  const inference: InferenceType = isInference(type) ? type : "llm_inference";
  const { data } = useQuery({ queryKey: ["stepProviders", inference], queryFn: LOADERS[inference], staleTime: 30_000, enabled: isInference(type) }, queryClient);

  return isInference(type) ? data ?? FALLBACK[inference] : [];
}
