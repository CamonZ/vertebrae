import { artifactFormat } from "./artifactFormat";
import { SandboxedHtml } from "./SandboxedHtml";
import { StatechartPreview } from "./StatechartPreview";
import { FlowSpecView } from "../shared/FlowSpecView";
import { PanelCode } from "../shared/PanelCode";
import type { Artifact } from "../../bindings";
import { parseHarnessJsonl } from "../../types/conversation";
import { MarkdownContent } from "../shared/MarkdownContent";
import { ReadOnlyConversationPreview } from "./ReadOnlyConversationPreview";

interface ArtifactPreviewBodyProps {
  artifact: Pick<Artifact, "id" | "filename" | "body" | "metadata">;
}

function RawArtifactBody({
  body,
  filename,
  diagnostic,
}: {
  body: string;
  filename: string;
  diagnostic: string;
}) {
  return (
    <div className="space-y-2">
      <p role="alert" className="text-content text-warn">
        {diagnostic}
      </p>
      <div data-testid="artifact-raw-body">
        <PanelCode
          source={body}
          language="text"
          filename={filename}
          label="Artifact source"
        />
      </div>
    </div>
  );
}

function JsonArtifactBody({ artifact }: ArtifactPreviewBodyProps) {
  try {
    const formatted = JSON.stringify(JSON.parse(artifact.body), null, 2);

    return (
      <div
        data-testid="artifact-json-preview"
        className="max-h-96 overflow-auto rounded-[var(--radius-md)] border border-border bg-bg font-mono text-secondary"
      >
        <PanelCode source={formatted} language="json" label="Artifact JSON" />
      </div>
    );
  } catch {
    return (
      <RawArtifactBody
        body={artifact.body}
        filename={artifact.filename}
        diagnostic="This artifact declares JSON content, but its body is not valid JSON. Showing its raw contents."
      />
    );
  }
}

function ConversationArtifactBody({ artifact }: ArtifactPreviewBodyProps) {
  const events = parseHarnessJsonl(artifact.body);
  if (events) return <ReadOnlyConversationPreview events={events} />;

  return (
    <RawArtifactBody
      body={artifact.body}
      filename={artifact.filename}
      diagnostic="This conversation transcript is malformed or uses an unsupported event type. Showing its raw contents."
    />
  );
}

export function ArtifactPreviewBody({ artifact }: ArtifactPreviewBodyProps) {
  if (!artifact.metadata) {
    return (
      <RawArtifactBody
        body={artifact.body}
        filename={artifact.filename}
        diagnostic="This artifact has no presentation metadata. Showing its raw contents."
      />
    );
  }

  switch (artifactFormat(artifact)) {
    case "statechart":
      return <StatechartPreview body={artifact.body} />;
    case "flow":
      return <FlowSpecView key={artifact.id} source={artifact.body} />;
    case "markdown":
      return <MarkdownContent text={artifact.body} />;
    case "html":
      return <SandboxedHtml html={artifact.body} title={artifact.filename} />;
    case "conversation":
      return <ConversationArtifactBody artifact={artifact} />;
    case "json":
      return <JsonArtifactBody artifact={artifact} />;
    case "code":
      return (
        <div data-testid="artifact-code-preview">
          <PanelCode
            source={artifact.body}
            language="text"
            filename={artifact.filename}
            label="Artifact source"
          />
        </div>
      );
  }
}
