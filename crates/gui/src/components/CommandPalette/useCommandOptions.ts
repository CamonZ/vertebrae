import { useEffect, useRef, useState } from "react";
import {
  matchesQuery,
  type PaletteItem,
  type PaletteScope,
} from "./paletteModel";
import type { PaletteContextScope } from "./paletteScopes";

export function useCommandOptions(
  contexts: readonly PaletteContextScope[],
  scope: PaletteScope,
  query: string,
  close: () => void
) {
  const text = query.trimStart().toLowerCase();
  const command = contexts
    .flatMap((context) => context.items)
    .find(
      (item) =>
        item.argument &&
        (scope === "all" || scope === item.scope) &&
        text.startsWith(item.label.toLowerCase() + " ")
    );
  const [results, setResults] = useState<PaletteItem[]>([]);
  const [message, setMessage] = useState("");
  const [busy, setBusy] = useState(false);
  const mounted = useRef(true);

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  useEffect(() => {
    let current = true;
    setResults([]);
    setMessage("");
    if (command?.argument) {
      setMessage("Loading…");
      void command.argument.load().then(
        (items) => {
          if (!current) return;
          setResults(items);
          setMessage("");
        },
        (error: unknown) => {
          if (current)
            setMessage(
              error instanceof Error ? error.message : "Could not load options."
            );
        }
      );
    }
    return () => {
      current = false;
    };
  }, [command]);

  async function execute(item: PaletteItem) {
    if (busy) return;
    setBusy(true);
    setMessage("");
    try {
      await item.run();
      if (mounted.current) close();
    } catch (error) {
      setMessage(
        error instanceof Error
          ? error.message
          : "Could not complete the command. Try again."
      );
    } finally {
      setBusy(false);
    }
  }

  const value = command
    ? query.trimStart().slice(command.label.length + 1)
    : query;
  const matches = results
    .filter((item) => matchesQuery(item, value))
    .sort((a, b) => a.label.localeCompare(b.label));

  return { command, value, matches, execute, busy, message };
}
