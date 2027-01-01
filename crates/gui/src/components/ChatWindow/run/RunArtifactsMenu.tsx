import type { ProjectScope } from "../../../bindings";
import { useRunArtifacts } from "../../../hooks/useRunArtifacts";
import { projectTargetForScope } from "../../../query/projectTarget";
import { useUIStore } from "../../../stores/uiStore";
import { Icon } from "../../atoms/Icon";
import { OverflowMenu } from "../../molecules/OverflowMenu";

export function RunArtifactsMenu({ runId, scope }: { runId: string; scope: ProjectScope | null }) {
  const { artifacts, isError, isFetching, retry } = useRunArtifacts(runId, scope);
  const openRunArtifact = useUIStore((state) => state.openRunArtifact);
  if (!scope) return null;

  if (isError) {
    return (
      <span role="alert" className="font-sans">
        Could not load artifacts.{" "}
        <button type="button" className="underline" disabled={isFetching} onClick={retry}>Retry</button>
      </span>
    );
  }

  const count = `${String(artifacts.length)} ${artifacts.length === 1 ? "artifact" : "artifacts"}`;
  return (
    <OverflowMenu
      label={`Run artifacts, ${count}`}
      triggerTitle="Open the latest version of an artifact linked to this run"
      triggerClassName="run-meta-trigger"
      trigger={
        <>
          {count}
          <Icon size="xs"><path d="m6 9 6 6 6-6" /></Icon>
        </>
      }
      align="start"
      testId="run-pane-artifacts"
      items={artifacts.map(({ artifact_id, filename, logical_name }) => ({
        key: artifact_id,
        label: filename,
        ...(logical_name && { title: logical_name }),
        onSelect: () => { openRunArtifact(runId, artifact_id, projectTargetForScope(scope)); },
      }))}
    />
  );
}
