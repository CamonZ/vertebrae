import {
  commands,
  type Artifact,
  type ArtifactAttachment,
  type ProjectScope,
} from "../../bindings";
import { queryClient, queryKeys, unwrapCommand } from "../../query";
import { presentationFor } from "./artifactFormat";

export type ArtifactSubject =
  | { kind: "file"; artifact: Artifact }
  | { kind: "draft"; taskId: string | null };

function attachmentOf(taskId: string | null): ArtifactAttachment {
  return taskId ? { kind: "task", task_id: taskId } : { kind: "project" };
}

async function writeArtifact(
  subject: ArtifactSubject,
  filename: string,
  body: string,
  scope: ProjectScope
): Promise<Artifact> {
  if (subject.kind === "draft") {
    const artifact = {
      filename,
      body,
      attachment: attachmentOf(subject.taskId),
      metadata: presentationFor(filename),
    };

    return unwrapCommand(commands.createArtifact(artifact, scope));
  }

  const saved = await unwrapCommand(
    commands.updateArtifact(subject.artifact.id, body, scope)
  );
  const withSavedBody = (item: Artifact) =>
    item.id === saved.id
      ? { ...item, body: saved.body, updated_at: saved.updated_at }
      : item;

  queryClient.setQueriesData<Artifact[] | Artifact | null>(
    { queryKey: queryKeys.artifacts.all(scope) },
    (data) =>
      Array.isArray(data)
        ? data.map(withSavedBody)
        : data && withSavedBody(data)
  );

  return withSavedBody(subject.artifact);
}

export async function saveArtifact(
  subject: ArtifactSubject,
  filename: string,
  body: string,
  scope: ProjectScope
): Promise<Artifact> {
  const saved = await writeArtifact(subject, filename.trim(), body, scope);

  void queryClient.invalidateQueries({
    queryKey: queryKeys.artifacts.all(scope),
  });

  return saved;
}
