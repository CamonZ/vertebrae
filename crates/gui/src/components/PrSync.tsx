import { useQuery } from "@tanstack/react-query";
import { savedProjectsOptions } from "../query/savedProjects";
import { useSelectedProjectScope } from "../stores/projectSelection";
import { useEffect } from "react";
import { retainPrSync } from "../stores/prSync";

/** Keeps the chats' PR links and checks current while the app runs. */
export function PrSync() {
  const connectionId = useSelectedProjectScope()?.connection_id ?? null;
  useQuery({ ...savedProjectsOptions(connectionId), enabled: !!connectionId });
  useEffect(() => retainPrSync(), []);
  return null;
}