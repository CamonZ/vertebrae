/** Where an artifact is resolved: project lookups omit attachments that only a run links. */
export type ArtifactSource = { kind: "project" } | { kind: "run"; runId: string };

export const PROJECT_ARTIFACT_SOURCE: ArtifactSource = { kind: "project" };

export function artifactSourceKey(source: ArtifactSource): readonly string[] {
  switch (source.kind) {
    case "project":
      return [source.kind];
    case "run":
      return [source.kind, source.runId];
  }
}
