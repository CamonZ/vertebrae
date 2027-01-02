import type { DaemonReadResult } from "../../daemons/useDaemonQuery";
import { Button } from "../atoms/Button";
import { ERROR, NOTE } from "../TaskDetail/placementStyles";

export function ReadError({ read }: { read: Pick<DaemonReadResult<unknown>, "error" | "errorKind" | "refetch"> }) {
  if (read.errorKind === "placement_policy_unsupported") {
    return <p className={NOTE}>This Sacrum does not support requirements yet. Update it to edit them here.</p>;
  }
  if (read.errorKind === "policy_version_unsupported") {
    return <p className={NOTE}>These requirements were saved by a newer version. Update Vertebrae to edit them.</p>;
  }
  if (read.errorKind === "invalid_input") {
    return (
      <p role="alert" className={`${ERROR} first-letter:uppercase`}>
        {read.error?.replace(/^invalid \w+: /, "")}. Go back to correct it.
      </p>
    );
  }

  return (
    <p role="alert" className={ERROR}>
      {read.errorKind === "unavailable" ? "Sacrum could not be reached." : read.error}{" "}
      <Button size="sm" variant="ghost" onClick={read.refetch}>Retry</Button>
    </p>
  );
}
