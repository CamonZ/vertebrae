import { open } from "@tauri-apps/plugin-dialog";
import { useCallback, useEffect, useState } from "react";
import { useNavigate } from "react-router-dom";
import {
  commands,
  events,
  type InitializeProjectResult,
  type LocalBackendProgressEvent,
  type LocalBackendRuntimes,
  type RuntimeKind,
  type SacrumConfigStatus as BackendConfigStatus,
  type SavedProject,
} from "../../bindings";
import { selectProjectScope } from "../../stores";
import type { BackendChoice, SetupView } from "./ProjectSetupViews";

const projectNameFromPath = (path: string) => path.split(/[\\/]/).filter(Boolean).at(-1) ?? "";
const isLikelyTokenError = (msg: string) => /\b(token|auth|unauthori[sz]ed|forbidden|401|403)\b/i.test(msg);

function useLocalRuntimes(enabled: boolean, retryKey: number) {
  const [localRuntime, setLocalRuntime] = useState<RuntimeKind>("docker");
  const [runtimeOptions, setRuntimeOptions] = useState<LocalBackendRuntimes | null>(null);
  const [runtimeDiscoveryError, setRuntimeDiscoveryError] = useState<string | null>(null);
  const [isLoadingRuntimes, setIsLoadingRuntimes] = useState(false);

  useEffect(() => {
    if (!enabled) return;
    let cancelled = false;
    setIsLoadingRuntimes(true);
    setRuntimeDiscoveryError(null);
    commands.localBackendRuntimes()
      .then((res) => {
        if (cancelled) return;
        if (res.status === "error") { setRuntimeDiscoveryError(res.error.message); return; }
        setRuntimeOptions(res.data);
        setLocalRuntime(res.data.saved_runtime ?? res.data.options.find((o) => o.installed)?.runtime ?? "docker");
      })
      .catch((err: unknown) => { if (!cancelled) setRuntimeDiscoveryError(`Could not discover container runtimes: ${String(err)}`); })
      .finally(() => { if (!cancelled) setIsLoadingRuntimes(false); });
    return () => { cancelled = true; };
  }, [enabled, retryKey]);

  return { localRuntime, setLocalRuntime, runtimeOptions, runtimeDiscoveryError, isLoadingRuntimes };
}

function useRemoteBackendStatus(enabled: boolean, retryKey: number, onLoaded: (s: BackendConfigStatus) => void, onError: (m: string) => void) {
  const [isLoading, setIsLoading] = useState(false);
  useEffect(() => {
    if (!enabled) return;
    let cancelled = false;
    setIsLoading(true);
    void commands.sacrumConfigStatus()
      .then((res) => { if (!cancelled) { if (res.status === "ok") onLoaded(res.data); else onError(res.error.message); } })
      .catch((e: unknown) => { if (!cancelled) onError(`Failed to load backend settings: ${String(e)}`); })
      .finally(() => { if (!cancelled) setIsLoading(false); });
    return () => { cancelled = true; };
  }, [enabled, retryKey, onLoaded, onError]);
  return isLoading;
}

function useLocalProgress(enabled: boolean) {
  const [progress, setProgress] = useState<LocalBackendProgressEvent | null>(null);
  useEffect(() => {
    if (!enabled) return;
    let cancelled = false;
    let unlisten: (() => void) | undefined;
    void events.localBackendProgressEvent
      .listen((e) => { if (!cancelled) setProgress(e.payload); })
      .then((cleanup) => { if (cancelled) cleanup(); else unlisten = cleanup; });
    return () => { cancelled = true; unlisten?.(); };
  }, [enabled]);
  return { progress, setProgress };
}

export function useProjectSetup() {
  const navigate = useNavigate();
  const [projects, setProjects] = useState<SavedProject[]>([]);
  const [isLoading, setIsLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [setupView, setSetupView] = useState<SetupView>("saved");
  const [backendChoice, setBackendChoice] = useState<BackendChoice | null>(null);
  const [backendStatus, setBackendStatus] = useState<BackendConfigStatus | null>(null);
  const [isSavingSettings, setIsSavingSettings] = useState(false);
  const [selectedPath, setSelectedPath] = useState("");
  const [projectName, setProjectName] = useState("");
  const [backendUrl, setBackendUrl] = useState("");
  const [backendToken, setBackendToken] = useState("");
  const [runtimeRetry, setRuntimeRetry] = useState(0);
  const [localAdoptionRequired, setLocalAdoptionRequired] = useState(false);
  const [isProvisioningLocal, setIsProvisioningLocal] = useState(false);
  const [formError, setFormError] = useState<string | null>(null);
  const [backendStatusRetryKey, setBackendStatusRetryKey] = useState(0);
  const [isInitializing, setIsInitializing] = useState(false);
  const [initializeResult, setInitializeResult] = useState<InitializeProjectResult | null>(null);

  const runtimes = useLocalRuntimes(backendChoice === "local", runtimeRetry);
  const { progress: localProgress, setProgress: setLocalProgress } = useLocalProgress(setupView === "project" && backendChoice === "local");
  const onStatusLoaded = useCallback((s: BackendConfigStatus) => { setBackendStatus(s); setBackendUrl(s.url); setFormError(null); }, []);
  const isLoadingBackendStatus = useRemoteBackendStatus(setupView === "project" && backendChoice === "remote" && !backendStatus, backendStatusRetryKey, onStatusLoaded, setFormError);

  const loadProjects = useCallback(async () => {
    setIsLoading(true); setError(null);
    try {
      const res = await commands.getProjects();
      if (res.status === "ok") {
        setProjects(res.data);
        if (res.data.length === 0) { setBackendChoice(null); setSetupView("backend"); }
      } else setError(res.error.message);
    } catch (e: unknown) { setError(`Failed to load projects: ${String(e)}`); }
    finally { setIsLoading(false); }
  }, []);

  useEffect(() => { void loadProjects(); }, [loadProjects]);

  const handleSelectProject = async (project: SavedProject) => {
    setIsLoading(true); setError(null);
    try {
      const res = await commands.setCurrentProject(project.slug);
      if (res.status === "ok") { selectProjectScope(res.data); void navigate("/"); }
      else setError(res.error.message);
    } catch (e: unknown) { setError(`Failed to select project: ${String(e)}`); }
    finally { setIsLoading(false); }
  };

  const handleRemoveProject = async (e: React.MouseEvent, project: SavedProject) => {
    e.stopPropagation();
    try {
      const res = await commands.removeProject(project.slug);
      if (res.status === "ok") await loadProjects(); else setError(res.error.message);
    } catch (err: unknown) { setError(`Failed to remove project: ${String(err)}`); }
  };

  const handleChooseFolder = async () => {
    setError(null); setFormError(null);
    try {
      const selected = await open({ directory: true, multiple: false, title: "Select Project Directory" });
      if (typeof selected === "string" && selected) {
        setSelectedPath(selected);
        setProjectName((cur) => cur || projectNameFromPath(selected));
      }
    } catch (e: unknown) { setFormError(`Failed to choose project folder: ${String(e)}`); }
  };

  const needsBackendSettings =
    backendStatus !== null && (!backendStatus.config_exists || !backendStatus.has_token || backendUrl.trim() !== backendStatus.url);

  const initAndSelect = async (path: string, name: string, checkTokenError: boolean) => {
    setInitializeResult(null);
    const init = await commands.initializeProject(path, name);
    if (init.status === "error") {
      if (checkTokenError && isLikelyTokenError(init.error.message)) {
        setBackendStatus((cur) => (cur ? { ...cur, has_token: false } : cur));
        setBackendToken("");
        setFormError("The backend rejected the API token. Enter a valid token and try again.");
      } else setFormError(init.error.message);
      return;
    }
    setInitializeResult(init.data);
    const sel = await commands.setCurrentProject(init.data.slug);
    if (sel.status === "error") { setFormError(sel.error.message); return; }
    selectProjectScope(sel.data);
    setSetupView("ignition");
  };

  const provisionLocal = async (name: string) => {
    const installed = runtimes.runtimeOptions?.options.some((o) => o.runtime === runtimes.localRuntime && o.installed);
    if (runtimes.isLoadingRuntimes || runtimes.runtimeDiscoveryError || !installed) {
      setFormError(runtimes.runtimeDiscoveryError ?? "Install the selected container runtime and its Compose provider, then retry.");
      return;
    }
    setFormError(null); setLocalProgress(null); setIsProvisioningLocal(true);
    try {
      const res = await commands.setupLocalBackend(localAdoptionRequired, runtimes.localRuntime);
      if (res.status === "error") { setFormError(res.error.message); return; }
      if (res.data.status === "adoption_required") {
        setLocalAdoptionRequired(true);
        setFormError(res.data.adoption_message ?? "A compatible vertebrae-dev backend was detected. Confirm adoption to continue.");
        return;
      }
      setLocalAdoptionRequired(false); setIsInitializing(true);
      await initAndSelect(selectedPath, name, false);
    } catch (e: unknown) { setFormError(`Failed to set up local backend: ${String(e)}`); }
    finally { setIsProvisioningLocal(false); setIsInitializing(false); }
  };

  const provisionRemote = async (name: string, url: string, token: string) => {
    if (!backendStatus) { setFormError("Backend settings are required before continuing."); return; }
    if (!backendStatus.has_token && !token) { setFormError("Backend API token is required."); return; }
    setIsSavingSettings(true); setIsInitializing(true); setFormError(null);
    try {
      if (needsBackendSettings) {
        const saved = await commands.saveSacrumSettings(url, token);
        if (saved.status === "error") { setFormError(saved.error.message); return; }
        setBackendStatus(saved.data); setBackendUrl(saved.data.url); setBackendToken("");
      }
      await initAndSelect(selectedPath, name, true);
    } catch (e: unknown) { setFormError(`Failed to initialize project: ${String(e)}`); }
    finally { setIsSavingSettings(false); setIsInitializing(false); }
  };

  const handleProjectContinue = async () => {
    const trimmedName = projectName.trim();
    if (!selectedPath) { setFormError("Choose a project folder before continuing."); return; }
    if (!trimmedName) { setFormError("Project name is required."); return; }
    if (backendChoice === "local") { await provisionLocal(trimmedName); return; }
    const trimmedUrl = backendUrl.trim();
    if (!trimmedUrl) { setFormError("Backend URL is required."); return; }
    await provisionRemote(trimmedName, trimmedUrl, backendToken.trim());
  };

  return {
    navigate, projects, isLoading, error, setError, setupView, setSetupView, backendChoice, setBackendChoice,
    backendStatus, isLoadingBackendStatus, isSavingSettings, selectedPath, projectName, setProjectName,
    backendUrl, setBackendUrl, backendToken, setBackendToken, runtimes, setRuntimeRetry, localProgress,
    setLocalProgress, localAdoptionRequired, setLocalAdoptionRequired, isProvisioningLocal, formError,
    setFormError, setBackendStatusRetryKey, isInitializing, initializeResult, needsBackendSettings,
    handleSelectProject, handleRemoveProject, handleChooseFolder, handleProjectContinue,
  };
}
