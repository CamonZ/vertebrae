/** Where the latest version is resolved: project lookups omit attachments that only a run links. */
export type LatestArtifactSource = { kind: "project" } | { kind: "run"; runId: string };

/** The version that one step execution wrote, whatever replaced it since. */
export interface ExecutionArtifactSource {
  kind: "execution";
  runId: string;
  executionId: string;
  revision: number;
}

export type ArtifactSource = LatestArtifactSource | ExecutionArtifactSource;

export const PROJECT_ARTIFACT_SOURCE: LatestArtifactSource = { kind: "project" };

export function artifactSourceKey(source: ArtifactSource): readonly string[] {
  switch (source.kind) {
    case "project":
      return [source.kind];
    case "run":
      return [source.kind, source.runId];
    case "execution":
      return [source.kind, source.runId, source.executionId, String(source.revision)];
  }
}
