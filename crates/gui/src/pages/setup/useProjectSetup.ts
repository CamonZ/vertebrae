import { open } from "@tauri-apps/plugin-dialog";
import { useCallback, useEffect, useState } from "react";
import { useNavigate } from "react-router-dom";
import { commands, type InitializeProjectResult, type SavedProject } from "../../bindings";
import { selectProjectScope } from "../../stores";
import type { SetupView } from "./ProjectSetupViews";

const projectNameFromPath = (path: string) => path.split(/[\\/]/).filter(Boolean).at(-1) ?? "";
const isLikelyTokenError = (message: string) => /\b(token|auth|unauthori[sz]ed|forbidden|401|403)\b/i.test(message);
const TOKEN_REJECTED = "The backend rejected the API token. Update it in Settings › This machine, then try again.";

export function useProjectSetup() {
  const navigate = useNavigate();
  const [projects, setProjects] = useState<SavedProject[]>([]);
  const [isLoading, setIsLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [setupView, setSetupView] = useState<SetupView>("saved");
  const [selectedPath, setSelectedPath] = useState("");
  const [projectName, setProjectName] = useState("");
  const [formError, setFormError] = useState<string | null>(null);
  const [isInitializing, setIsInitializing] = useState(false);
  const [initializeResult, setInitializeResult] = useState<InitializeProjectResult | null>(null);

  const loadProjects = useCallback(async () => {
    setIsLoading(true);
    setError(null);

    try {
      const res = await commands.getProjects();
      if (res.status === "ok") {
        setProjects(res.data);
        if (res.data.length === 0) setSetupView("project");
      } else setError(res.error.message);
    } catch (e: unknown) {
      setError(`Failed to load projects: ${String(e)}`);
    } finally {
      setIsLoading(false);
    }
  }, []);

  useEffect(() => { void loadProjects(); }, [loadProjects]);

  const handleSelectProject = async (project: SavedProject) => {
    setIsLoading(true);
    setError(null);

    try {
      const res = await commands.setCurrentProject(project.slug);
      if (res.status === "ok") { selectProjectScope(res.data); void navigate("/"); }
      else setError(res.error.message);
    } catch (e: unknown) {
      setError(`Failed to select project: ${String(e)}`);
    } finally {
      setIsLoading(false);
    }
  };

  const handleRemoveProject = async (e: React.MouseEvent, project: SavedProject) => {
    e.stopPropagation();

    try {
      const res = await commands.removeProject(project.slug);
      if (res.status === "ok") await loadProjects(); else setError(res.error.message);
    } catch (err: unknown) {
      setError(`Failed to remove project: ${String(err)}`);
    }
  };

  const handleChooseFolder = async () => {
    setError(null);
    setFormError(null);

    try {
      const selected = await open({ directory: true, multiple: false, title: "Select Project Directory" });
      if (typeof selected === "string" && selected) {
        setSelectedPath(selected);
        setProjectName((current) => current || projectNameFromPath(selected));
      }
    } catch (e: unknown) {
      setFormError(`Failed to choose project folder: ${String(e)}`);
    }
  };

  const initializeAndSelect = async (path: string, name: string) => {
    setInitializeResult(null);

    const init = await commands.initializeProject(path, name);
    if (init.status === "error") {
      setFormError(isLikelyTokenError(init.error.message) ? TOKEN_REJECTED : init.error.message);
      return;
    }

    setInitializeResult(init.data);

    const selected = await commands.setCurrentProject(init.data.slug);
    if (selected.status === "error") { setFormError(selected.error.message); return; }

    selectProjectScope(selected.data);
    setSetupView("ignition");
  };

  const handleProjectContinue = async () => {
    const trimmedName = projectName.trim();
    if (!selectedPath) { setFormError("Choose a project folder before continuing."); return; }
    if (!trimmedName) { setFormError("Project name is required."); return; }

    setIsInitializing(true);
    setFormError(null);

    try {
      await initializeAndSelect(selectedPath, trimmedName);
    } catch (e: unknown) {
      setFormError(`Failed to initialize project: ${String(e)}`);
    } finally {
      setIsInitializing(false);
    }
  };

  return {
    navigate, projects, isLoading, error, setError, setupView, setSetupView, selectedPath, projectName,
    setProjectName, formError, setFormError, isInitializing, initializeResult,
    handleSelectProject, handleRemoveProject, handleChooseFolder, handleProjectContinue,
  };
}
