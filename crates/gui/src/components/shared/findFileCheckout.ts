import { commands } from "../../bindings";
import { unwrapCommand } from "../../query/commandResult";

/**
 * The first of `checkouts` in which `path` is a file, else null. Only a path
 * that is absent lets a later checkout answer: a directory or an unsafe or
 * unreadable path does not.
 */
export async function findFileCheckout(
  path: string,
  checkouts: readonly string[]
): Promise<string | null> {
  for (const checkout of checkouts) {
    try {
      if (await unwrapCommand(commands.worktreeFileExists(checkout, path))) return checkout;
      const body = await unwrapCommand(commands.readWorktreeFile(checkout, path));
      if (body.kind !== "missing") return null;
    } catch {
      return null;
    }
  }
  return null;
}
