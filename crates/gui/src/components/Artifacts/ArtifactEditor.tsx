import { useDeferredValue, type ReactNode } from "react";
import type { SupportedLanguages } from "@pierre/diffs";
import { PanelCode } from "../shared/PanelCode";
import { MarkdownContent } from "../shared/MarkdownContent";
import { FlowSpecView } from "../shared/FlowSpecView";
import { sourceProblem, type ArtifactFormat } from "./artifactFormat";
import { problemText, type SourceProblem } from "./jsonSyntax";
import { JsonTree } from "./JsonTree";
import { SandboxedHtml } from "./SandboxedHtml";
import { StatechartPreview } from "./StatechartPreview";

const SOURCE_LANGUAGE: Readonly<Record<ArtifactFormat, SupportedLanguages>> = {
  markdown: "markdown",
  json: "json",
  html: "html",
  statechart: "json",
  flow: "yaml",
  conversation: "json",
  code: "text",
};

function preview(
  format: ArtifactFormat,
  body: string,
  title: string
): ReactNode {
  const readable = sourceProblem(format, body) === null;

  switch (format) {
    case "markdown":
      return <MarkdownContent text={body} />;
    case "html":
      return <SandboxedHtml html={body} title={`${title} preview`} />;
    case "json":
      return readable ? <JsonTree value={JSON.parse(body) as unknown} /> : null;
    case "statechart":
      return readable ? <StatechartPreview body={body} /> : null;
    case "flow":
      return <FlowSpecView source={body} />;
    case "conversation":
    case "code":
      return null;
  }
}

interface ArtifactEditorProps {
  format: ArtifactFormat;
  filename: string;
  body: string;
  problem: SourceProblem | null;
  onChange: (body: string) => void;
}

export function ArtifactEditor({
  format,
  filename,
  body,
  problem,
  onChange,
}: ArtifactEditorProps) {
  const shown = useDeferredValue(body);

  const title = filename.trim() || "New artifact";
  const description = problem ? problemText(problem) : null;
  const rendered = shown.trim() ? preview(format, shown, title) : null;

  return (
    <div
      className="artifact-editor"
      data-split={rendered !== null}
      data-testid="artifact-editor"
    >
      <section className="artifact-editor-source" aria-label="Source">
        <PanelCode
          key={format}
          document
          source={body}
          language={SOURCE_LANGUAGE[format]}
          {...(filename.trim() ? { filename } : {})}
          label={`${title} source`}
          onChange={onChange}
          error={description}
        />

        {description && (
          <p role="alert" className="artifact-editor-problem">
            {description}
          </p>
        )}
      </section>

      {rendered !== null && (
        <section className="artifact-editor-preview" aria-label="Preview">
          {rendered}
        </section>
      )}
    </div>
  );
}
