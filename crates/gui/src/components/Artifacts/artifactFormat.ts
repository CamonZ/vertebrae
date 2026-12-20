import type { ArtifactLinkMetadata } from "../../bindings";
import { parseFlowSpec } from "../MachineDiagram/flow/parse";
import { isFlowMetadata } from "./flowArtifact";
import { jsonSyntaxProblem, type SourceProblem } from "./jsonSyntax";
import { isStatechartMetadata, parseStatechart } from "./statechart";

export type ArtifactFormat =
  | "markdown"
  | "json"
  | "html"
  | "statechart"
  | "flow"
  | "conversation"
  | "code";

export interface ArtifactSource {
  filename: string;
  metadata?: ArtifactLinkMetadata | null | undefined;
}

const DOCUMENT_FORMATS: Readonly<Record<string, string>> = {
  md: "markdown",
  markdown: "markdown",
  htm: "html",
  html: "html",
  yml: "yaml",
};

function extensionOf(
  filename: string
): { stem: string; extension: string } | null {
  const name = filename.trim().toLowerCase();
  const dot = name.lastIndexOf(".");
  const stem = name.slice(0, dot);
  const extension = name.slice(dot + 1);

  if (dot < 0 || stem === "" || stem.endsWith("/") || extension.includes("/"))
    return null;

  return { stem, extension };
}

function metadata(
  contentKind: string,
  format: string,
  extensions: ArtifactLinkMetadata["extensions"] = {}
): ArtifactLinkMetadata {
  return {
    version: 1,
    content_kind: contentKind,
    format,
    origin: "gui",
    presentation: "rendered",
    extensions,
  };
}

export function presentationFor(filename: string): ArtifactLinkMetadata {
  const parts = extensionOf(filename);

  if (!parts) return metadata("document", "text");

  const { stem, extension } = parts;

  if (stem.endsWith(".statechart") && extension === "json") {
    return metadata("statechart", "json", { statechart_format: "xstate-v5" });
  }

  if (stem.endsWith(".flow") && ["json", "yaml", "yml"].includes(extension)) {
    return metadata("flow", extension === "json" ? "json" : "yaml", {
      flow_format: "flow-v1",
    });
  }

  return metadata("document", DOCUMENT_FORMATS[extension] ?? extension);
}

export function artifactFormat({
  filename,
  metadata,
}: ArtifactSource): ArtifactFormat {
  const presentation = metadata ?? presentationFor(filename);

  if (isStatechartMetadata(presentation)) return "statechart";
  if (isFlowMetadata(presentation)) return "flow";

  if (
    presentation.content_kind === "conversation" &&
    presentation.format === "jsonl" &&
    presentation.presentation === "raw"
  ) {
    return "conversation";
  }

  switch (presentation.format) {
    case "markdown":
    case "json":
    case "html":
      return presentation.format;
    default:
      return "code";
  }
}

function statechartProblem(body: string): SourceProblem | null {
  const syntax = jsonSyntaxProblem(body);
  if (syntax) return syntax;

  try {
    parseStatechart(body);
    return null;
  } catch (error) {
    return {
      message: error instanceof Error ? error.message : "Invalid statechart.",
      line: null,
    };
  }
}

function flowProblem(body: string): SourceProblem | null {
  const parsed = parseFlowSpec(body);
  if (parsed.ok) return null;

  return {
    message: parsed.errors.map((error) => error.message).join(" "),
    line: null,
  };
}

export function sourceProblem(
  format: ArtifactFormat,
  body: string
): SourceProblem | null {
  switch (format) {
    case "json":
      return jsonSyntaxProblem(body);
    case "statechart":
      return statechartProblem(body);
    case "flow":
      return flowProblem(body);
    case "markdown":
    case "html":
    case "conversation":
    case "code":
      return null;
  }
}
