import { useQuery } from "@tanstack/react-query";
import { homeDir } from "@tauri-apps/api/path";
import { queryClient } from "../../query/queryClient";
import { queryKeys } from "../../query/queryKeys";

async function loadHomeDirectory(): Promise<string | null> {
  try {
    const home: unknown = await homeDir();
    return typeof home === "string" ? home : null;
  } catch {
    return null;
  }
}

export function useHomeDirectory(): string | null {
  const { data } = useQuery({ queryKey: queryKeys.homeDirectory(), queryFn: loadHomeDirectory }, queryClient);

  return data ?? null;
}
