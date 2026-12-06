import { useEffect } from "react";
import { useQuery } from "@tanstack/react-query";
import { commands } from "../bindings";
import { retireDaemonQueriesForIdentity } from "../daemons/errors";
import { queryKeys, unwrapCommand } from "../query";

interface SacrumConnection {
  identity: string | null;
  isLoading: boolean;
}

export const sacrumConnectionQuery = {
  queryKey: queryKeys.sacrumConnection(),
  queryFn: () => unwrapCommand(commands.getSacrumConnectionIdentity()),
};

export function useSacrumConnection(): SacrumConnection {
  const query = useQuery(sacrumConnectionQuery);

  useEffect(() => {
    if (query.data === undefined) {
      return;
    }
    retireDaemonQueriesForIdentity(query.data);
  }, [query.data]);

  return { identity: query.data ?? null, isLoading: query.isPending };
}
