import { useEffect, useState } from "react";
import { commands, events, type LocalChatHarnessCatalog, type LocalFileEditor } from "../../bindings";
import type { ConfigSection } from "../../components/settings/SharedConfigSettings";
import { useGuiUpdateStore } from "../../stores/guiUpdateStore";

export type SettingsSection = "chat" | "appearance" | "code_editor" | "machine" | "updates" | ConfigSection;

export const CONFIG_SECTIONS = new Set<SettingsSection>([
  "decision_model", "providers", "connection", "observability",
]);

export const SETTINGS_COPY: Record<SettingsSection, { title: string; description: string }> = {
  chat: { title: "Chat", description: "Chat sessions are agent runs. These settings apply to new sessions; open and resumed sessions keep the configuration they started with." },
  appearance: { title: "Appearance", description: "Choose how Vertebrae should look across the application." },
  code_editor: { title: "Diffs & code editor", description: "Configure code and diff presentation, file links and inline code discussions." },
  machine: { title: "This machine", description: "The tools, agents, backend and agent files Vertebrae uses on this computer. Open a row to change or fix it." },
  updates: { title: "Updates", description: "Review signed release metadata before deciding whether to approve an update." },
  providers: { title: "Providers & Models", description: "Configure the providers and models available on this machine." },
  connection: { title: "Connection", description: "Manage the backend connection saved on this machine." },
  decision_model: { title: "Decision Model", description: "Choose a model for background decisions about tool edits, worktrees and session context." },
  observability: { title: "Observability", description: "Choose which telemetry Vertebrae sends to your collector." },
};

export function useHarnessCatalog(revision: number) {
  const [catalog, setCatalog] = useState<LocalChatHarnessCatalog | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [isLoading, setIsLoading] = useState(true);

  useEffect(() => {
    let cancelled = false;
    setIsLoading(true);
    void commands.getSupportedLocalChatHarnesses()
      .then((res) => {
        if (cancelled) return;
        if (res.status === "ok") { setCatalog(res.data); setError(null); }
        else setError(res.error.message);
      })
      .catch((r: unknown) => { if (!cancelled) setError(r instanceof Error ? r.message : "Could not load harness capabilities."); })
      .finally(() => { if (!cancelled) setIsLoading(false); });
    return () => { cancelled = true; };
  }, [revision]);

  return { catalog, error, isLoading };
}

export function useExternalEditors(enabled: boolean) {
  const [editors, setEditors] = useState<LocalFileEditor[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!enabled) return;
    let cancelled = false;
    setLoading(true);
    setError(null);
    void commands.getLocalFileEditors()
      .then((res) => {
        if (cancelled) return;
        if (res.status === "ok") { setEditors(res.data); setError(null); }
        else { setEditors([]); setError(res.error.message); }
      })
      .catch(() => { if (!cancelled) { setEditors([]); setError("Could not load installed applications."); } })
      .finally(() => { if (!cancelled) setLoading(false); });
    return () => { cancelled = true; };
  }, [enabled]);

  return { editors, loading, error };
}

export function useLocalBackendProgressListener() {
  useEffect(() => {
    let cancelled = false;
    let unlisten: (() => void) | undefined;
    void events.localBackendProgressEvent
      .listen((event) => {
        if (cancelled) return;
        useGuiUpdateStore.setState((state) => {
          if (state.localBackend.adoption.status !== "adopting") return state;
          return {
            ...state,
            localBackend: {
              ...state.localBackend,
              adoption: { status: "adopting", stage: event.payload.stage, message: event.payload.message },
            },
          };
        });
      })
      .then((cleanup) => { if (cancelled) cleanup(); else unlisten = cleanup; });
    return () => { cancelled = true; unlisten?.(); };
  }, []);
}
