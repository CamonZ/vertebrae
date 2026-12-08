import { useQuery } from "@tanstack/react-query";
import { commands, type GateField, type JsonValue } from "../bindings";
import { queryClient, queryKeys } from "../query";

const NO_FIELDS: GateField[] = [];

/**
 * Top-level properties of a gate's `output_schema`, derived by the Rust
 * backend so the panel and gate chats share one parser. Empty while loading
 * and when there is no schema.
 */
export function useGateFields(outputSchema: unknown): GateField[] {
  const schemaJson =
    outputSchema === null || outputSchema === undefined
      ? null
      : JSON.stringify(outputSchema);
  const query = useQuery(
    {
      queryKey: queryKeys.gateFields(schemaJson ?? ""),
      queryFn: () =>
        commands.humanInputGateFields(JSON.parse(schemaJson ?? "null") as JsonValue),
      enabled: schemaJson !== null,
      staleTime: Infinity,
    },
    queryClient
  );
  return query.data ?? NO_FIELDS;
}
