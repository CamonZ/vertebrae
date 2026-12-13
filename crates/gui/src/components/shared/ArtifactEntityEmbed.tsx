import { useContext, type ReactNode } from "react";
import { QueryClientContext, QueryClientProvider } from "@tanstack/react-query";
import { queryClient } from "../../query/queryClient";
import { projectTargetKey } from "../../query/projectTarget";
import { useArtifactPresentations } from "../../hooks/useArtifactPresentations";
import { StatechartPreview } from "../Artifacts/StatechartPreview";
import { isStatechartMetadata } from "../Artifacts/statechart";
import { isFlowMetadata } from "../Artifacts/flowArtifact";
import { FlowSpecView } from "./FlowSpecView";
import { useVtbEntityTarget } from "./vtbEntityScope";

function ResolvedArtifactEmbed({
  id,
  children,
}: {
  id: string;
  children: ReactNode;
}) {
  const target = useVtbEntityTarget();
  const { artifacts, error, refetch } = useArtifactPresentations(target);
  const artifact = artifacts.find((item) => item.id === id);
  const showStatechart = artifact && isStatechartMetadata(artifact.metadata);
  const showFlow = artifact && isFlowMetadata(artifact.metadata);
  const embedKey = `${projectTargetKey(target)}:${id}`;

  return (
    <span>
      {children}
      {error && (
        <span className="block text-content" role="alert">
          Unable to load artifact.{" "}
          <button type="button" onClick={refetch}>
            Retry artifact
          </button>
        </span>
      )}
      {showStatechart && (
        <StatechartPreview key={embedKey} body={artifact.body} />
      )}
      {showFlow && <FlowSpecView key={embedKey} source={artifact.body} />}
    </span>
  );
}

export function ArtifactEntityEmbed(props: {
  id: string;
  children: ReactNode;
}) {
  const existingClient = useContext(QueryClientContext);

  if (existingClient) {
    return <ResolvedArtifactEmbed {...props} />;
  }

  return (
    <QueryClientProvider client={queryClient}>
      <ResolvedArtifactEmbed {...props} />
    </QueryClientProvider>
  );
}
