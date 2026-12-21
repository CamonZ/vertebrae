import { useCallback } from "react";
import { useNavigate } from "react-router-dom";
import { queryClient } from "../../query/queryClient";
import { savedProjectsOptions } from "../../query/savedProjects";
import { getSelectedProjectScope } from "../../stores/projectSelection";
import { useUIStore } from "../../stores/uiStore";

async function hasNoProjects() {
  if (getSelectedProjectScope()) return false;

  try {
    const projects = await queryClient.fetchQuery({ ...savedProjectsOptions(null), staleTime: 0 });
    return projects.length === 0;
  } catch {
    return false;
  }
}

export function useStartAddProject() {
  const navigate = useNavigate();
  const openProjectDraft = useUIStore((state) => state.openProjectDraft);

  return useCallback(async () => {
    if (await hasNoProjects()) void navigate("/tasks");
    else openProjectDraft();
  }, [navigate, openProjectDraft]);
}
