import { useCallback } from "react";
import { useLocation, useNavigate } from "react-router-dom";
import { activateProject } from "./projectActivation";
import type { SwitcherProject } from "./projectSwitcherModel";

export function useActivateProject() {
  const navigate = useNavigate();
  const { pathname, search } = useLocation();

  return useCallback(
    async (project: SwitcherProject) => {
      const result = await activateProject(project);

      if (result.status === "ok" && search) {
        void navigate(pathname, { replace: true });
      }

      return result;
    },
    [navigate, pathname, search]
  );
}
