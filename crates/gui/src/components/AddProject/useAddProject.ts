import { useEffect, useRef, useState } from "react";
import { commands, type TicketNumbering } from "../../bindings";
import { errorMessage, unwrapCommand } from "../../query";
import { queryClient } from "../../query/queryClient";
import { queryKeys } from "../../query/queryKeys";
import { getSelectedProjectScope } from "../../stores/projectSelection";
import { useActivateProject } from "../ProjectSwitcher/useActivateProject";
import { addErrorMessage } from "./projectDraft";

type AddState = { status: "idle" } | { status: "adding" } | { status: "failed"; message: string };

function useIsMounted() {
  const mounted = useRef(false);

  useEffect(() => {
    mounted.current = true;
    return () => { mounted.current = false; };
  }, []);

  return mounted;
}

function refreshSavedProjects() {
  const connectionId = getSelectedProjectScope()?.connection_id ?? null;

  void queryClient.invalidateQueries({ queryKey: queryKeys.savedProjects(connectionId) });
}

export function useAddProject() {
  const activate = useActivateProject();
  const mounted = useIsMounted();
  const [state, setState] = useState<AddState>({ status: "idle" });

  const register = async (path: string, name: string, numbering: TicketNumbering) => {
    const project = await unwrapCommand(commands.initializeProject(path, name, numbering));

    if (mounted.current) {
      const activation = await activate(project);
      if (activation.status === "error") throw new Error(activation.message);
    }

    refreshSavedProjects();
  };

  const add = async (path: string, name: string, numbering: TicketNumbering) => {
    if (state.status === "adding") return;
    setState({ status: "adding" });

    try {
      await register(path, name, numbering);
      setState({ status: "idle" });
    } catch (error) {
      setState({ status: "failed", message: addErrorMessage(errorMessage(error)) });
    }
  };

  const clearError = () => {
    setState((current) => (current.status === "failed" ? { status: "idle" } : current));
  };

  return {
    adding: state.status === "adding",
    error: state.status === "failed" ? state.message : null,
    add,
    clearError,
  };
}
