import { useCallback } from "react";
import { useLocation, useNavigate } from "react-router-dom";
import { activateProject } from "./projectActivation";
import type { SavedProject } from "../../bindings";

export function useActivateProject() {
  const navigate = useNavigate();
  const { pathname, search } = useLocation();

  return useCallback(
    async (project: SavedProject) => {
      const result = await activateProject(project);

      if (result.status === "ok" && search) {
        void navigate(pathname, { replace: true });
      }

      return result;
    },
    [navigate, pathname, search]
  );
}
