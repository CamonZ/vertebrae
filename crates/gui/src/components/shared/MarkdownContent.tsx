import {
  createContext, createElement, lazy, memo, Suspense, useContext, useEffect,
  useId, useMemo, useRef, useState,
  type ComponentPropsWithoutRef, type ComponentType, type CSSProperties, type ReactNode,
} from "react";
import Markdown, { defaultUrlTransform, type Components, type ExtraProps, type Options } from "react-markdown";
import { openUrl } from "@tauri-apps/plugin-opener";
import remarkBreaks from "remark-breaks";
import remarkGfm from "remark-gfm";
import { requestMermaidSvg } from "../../mermaid/requestMermaidSvg";
import { loadGraphviz } from "../../utils/graphviz";
import { useNearViewport } from "../../hooks/useNearViewport";
import { isLocalFileLocation } from "./localFileReference";
import { MarkdownFileReference, MarkdownFileReferences } from "./MarkdownFileReferences";
import { matchMath, mayContainMath, remarkChatMath } from "./mathSyntax";
import { StatechartDiagramBlock } from "./StatechartDiagramBlock";
import { FlowBlock } from "./FlowBlock";
import { CallDiffBlock, CallTreeBlock } from "./CallDiagramBlock";
import { DiagramFrame } from "./DiagramFrame";
import { useDiagramBox } from "./diagramBox";
import { VtbEntityMarkdownLink } from "./VtbEntityLink";
import { parseVtbEntityHref } from "./vtbEntityLinkTarget";

interface MarkdownContentProps {
  text: string;
  projectPath?: string | null | undefined;
  referenceReplyId?: string | undefined;
}

interface MarkdownProjectContextValue {
  projectPath: string | null;
  roots: readonly string[];
}

const MarkdownProjectContext = createContext<MarkdownProjectContextValue>({ projectPath: null, roots: [] });
const MarkdownRenderContext = createContext<string>("");

export function MarkdownProjectRootProvider({
  projectPath, projectRoots, children,
}: {
  projectPath?: string | null | undefined;
  projectRoots?: readonly string[] | undefined;
  children: ReactNode;
}) {
  const value = useMemo<MarkdownProjectContextValue>(() => {
    const normalized = projectPath ?? null;
    const roots = Array.from(
      new Set([normalized, ...(projectRoots ?? [])].filter((v): v is string => Boolean(v)))
    );
    return { projectPath: normalized, roots };
  }, [projectPath, projectRoots]);

  return <MarkdownProjectContext.Provider value={value}>{children}</MarkdownProjectContext.Provider>;
}

const remarkPlugins = [remarkGfm, remarkBreaks];
const CodeSnippet = lazy(() => import("./CodeSnippet"));
const MarkdownMath = lazy(() => import("./MarkdownMath"));

function PlainCodeSnippet({ source }: { source: string }) {
  return (
    <div className="px-3 py-3 font-mono text-code leading-[1.6] whitespace-pre text-fg">
      <code>{source}</code>
    </div>
  );
}

function HighlightedCodeBlock({
  language, source, diagramError,
}: { language: string; source: string; diagramError?: string }) {
  // Reserve the text's height: highlighting replaces the block, and a chat
  // following its end would lose its place while the block is empty.
  const lines = source.split("\n").length;
  const hasLanguage = language !== "text";
  const bodyRef = useRef<HTMLDivElement>(null);
  const highlight = useNearViewport(bodyRef);

  return (
    <div
      className={`group relative mb-2 max-w-full min-w-0 overflow-hidden rounded-[var(--radius-md)] border bg-bg ${
        diagramError ? "border-err/50" : "border-border/50"
      }`}
      data-testid={diagramError ? "diagram-fallback" : undefined}
    >
      {(hasLanguage || diagramError) && (
        <div className="flex flex-wrap items-center gap-2 border-b border-border/50 px-3 py-1">
          {hasLanguage && <span className="font-mono text-meta text-fg-mute">{language}</span>}
          {diagramError && <span className="font-mono text-meta text-err">{diagramError}</span>}
        </div>
      )}
      <div
        ref={bodyRef}
        className="max-h-96 max-w-full overflow-auto"
        style={{ minHeight: `min(24rem, calc(${String(lines)} * 1.6 * var(--text-code) + 1.5rem))` }}
      >
        {highlight ? (
          <Suspense fallback={<PlainCodeSnippet source={source} />}>
            <CodeSnippet language={language} source={source} />
          </Suspense>
        ) : (
          <PlainCodeSnippet source={source} />
        )}
      </div>
    </div>
  );
}

type RenderedDiagram = { document: string; frameStyle: CSSProperties };
type DiagramRenderResult =
  | { status: "rendering" }
  | ({ status: "rendered" } & RenderedDiagram)
  | { status: "error"; message: string };
type SvgDiagramRenderer = {
  kind: "svg";
  label: string;
  render?: (source: string, elementId: string, signal?: AbortSignal) => Promise<RenderedDiagram>;
};
type DiagramRenderer =
  | SvgDiagramRenderer
  | { kind: "component"; label: string; component: ComponentType<{ source: string }>; titled?: boolean };

const MAX_MERMAID_SVG_LENGTH = 1_000_000;
const BLOCKED_SVG_ELEMENTS = new Set([
  "script", "foreignobject", "iframe", "object", "embed", "audio", "video", "canvas", "link", "meta",
]);

function isDangerousSvgAttribute(name: string, value: string): boolean {
  if (name.startsWith("on") || name === "src") return true;
  if ((name === "href" || name === "xlink:href") && !value.startsWith("#")) return true;
  if (/javascript:|data:text\/html/.test(value)) return true;
  return name === "style" && /url\(|expression\(/.test(value);
}

function sanitizeSvgElement(element: Element): void {
  for (const attr of Array.from(element.attributes)) {
    if (isDangerousSvgAttribute(attr.name.toLowerCase(), attr.value.trim().toLowerCase())) {
      element.removeAttribute(attr.name);
    }
  }
}

type SvgSize = { width: number; height: number; maxWidth?: number };

function parseSvgNumber(value: string | null): number | null {
  const match = value?.trim().match(/^(\d+(?:\.\d+)?)/);
  const parsed = match ? Number(match[1]) : NaN;
  return Number.isFinite(parsed) && parsed > 0 ? parsed : null;
}

function parseViewBoxSize(root: Element): { width: number; height: number } | null {
  const parts = root.getAttribute("viewBox")?.trim().split(/[\s,]+/).map(Number);
  if (parts?.length !== 4) return null;
  const width = parts.at(2) ?? NaN;
  const height = parts.at(3) ?? NaN;
  return Number.isFinite(width) && Number.isFinite(height) && width > 0 && height > 0
    ? { width, height }
    : null;
}

function svgSize(root: Element): SvgSize {
  const styleMatch = root.getAttribute("style")?.match(/(?:^|;)\s*max-width\s*:\s*([^;]+)/i);
  const maxWidth = parseSvgNumber(styleMatch?.[1] ?? null) ?? undefined;
  const viewBox = parseViewBoxSize(root);
  if (viewBox) return maxWidth !== undefined ? { ...viewBox, maxWidth } : viewBox;
  const width = parseSvgNumber(root.getAttribute("width"));
  const height = parseSvgNumber(root.getAttribute("height"));
  if (width && height) return { width, height, maxWidth: maxWidth ?? width };
  return { width: 16, height: 9 };
}

function sanitizeSvg(svg: string): { svg: string; size: SvgSize } | null {
  const doc = new DOMParser().parseFromString(svg, "image/svg+xml");
  if (doc.querySelector("parsererror")) return null;
  const root = doc.documentElement;
  if (root.tagName.toLowerCase() !== "svg") return null;
  const size = svgSize(root);
  const walker = doc.createTreeWalker(root, NodeFilter.SHOW_ELEMENT);
  const toRemove: Element[] = [];
  sanitizeSvgElement(root);
  while (walker.nextNode()) {
    const el = walker.currentNode as Element;
    if (BLOCKED_SVG_ELEMENTS.has(el.tagName.toLowerCase())) toRemove.push(el);
    else sanitizeSvgElement(el);
  }
  for (const el of toRemove) el.remove();
  return { svg: new XMLSerializer().serializeToString(root), size };
}

function finalizeSvgDiagram(svg: string): RenderedDiagram {
  const sanitized = sanitizeSvg(svg);
  if (!sanitized) throw new Error("Renderer returned an invalid SVG.");
  const { width, height, maxWidth } = sanitized.size;
  const frameStyle: CSSProperties = {
    aspectRatio: `${String(width)} / ${String(height)}`,
    ...(maxWidth ? { maxWidth: `${String(maxWidth)}px` } : {}),
  };
  const document = `<!doctype html><html><head><meta charset="utf-8" />
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; img-src data:;" />
<style>html, body { margin: 0; height: 100%; background: transparent; overflow: hidden; }
svg { display: block; width: 100% !important; height: 100% !important; max-width: none !important; }</style>
</head><body>${sanitized.svg}</body></html>`;
  return { document, frameStyle };
}

async function renderDotDiagram(source: string): Promise<RenderedDiagram> {
  return finalizeSvgDiagram((await loadGraphviz()).dot(source));
}

async function renderMermaidDiagram(
  source: string, elementId: string, signal?: AbortSignal
): Promise<RenderedDiagram> {
  const svg = await requestMermaidSvg(source, elementId, signal);
  if (svg.length > MAX_MERMAID_SVG_LENGTH) throw new Error("Renderer returned an SVG that is too large.");
  return finalizeSvgDiagram(svg);
}

const diagramRenderers: Partial<Record<string, DiagramRenderer>> = {
  statechart: { kind: "component", label: "Statechart", component: StatechartDiagramBlock },
  flow: { kind: "component", label: "Flow", component: FlowBlock },
  calltree: { kind: "component", label: "Call tree", component: CallTreeBlock, titled: true },
  calldiff: { kind: "component", label: "Call diff", component: CallDiffBlock, titled: true },
  mermaid: { kind: "svg", label: "Mermaid", render: renderMermaidDiagram },
  mmd: { kind: "svg", label: "Mermaid", render: renderMermaidDiagram },
  dot: { kind: "svg", label: "DOT", render: renderDotDiagram },
  graphviz: { kind: "svg", label: "DOT", render: renderDotDiagram },
  d2: { kind: "svg", label: "D2" },
  plantuml: { kind: "svg", label: "PlantUML" },
  puml: { kind: "svg", label: "PlantUML" },
  kroki: { kind: "svg", label: "Kroki" },
};

function diagramElementId(prefix: string, source: string): string {
  let hash = 0;
  for (let i = 0; i < source.length; i++) hash = (hash * 31 + source.charCodeAt(i)) >>> 0;
  return `${prefix}-${hash.toString(36)}`;
}

function diagramErrorMessage(label: string, error: unknown): string {
  return error instanceof Error && error.message.trim()
    ? `Unable to render ${label} diagram: ${error.message}`
    : `Unable to render ${label} diagram.`;
}

function SvgDiagramFrame({ document, frameStyle, label }: RenderedDiagram & { label: string }) {
  const box = useDiagramBox();
  const style: CSSProperties = box?.fill
    ? { flex: "1 1 0", minHeight: 0 }
    : box?.widened
      ? { aspectRatio: frameStyle.aspectRatio }
      : frameStyle;
  return <iframe className="block w-full overflow-hidden bg-transparent" sandbox="" srcDoc={document} style={style} title={`${label} diagram`} />;
}

function DiagramBlock({
  language, source, renderer,
}: { language: string; source: string; renderer: SvgDiagramRenderer }) {
  const reactId = useId().replace(/[^a-zA-Z0-9_-]/g, "");
  const [result, setResult] = useState<DiagramRenderResult>({ status: "rendering" });

  useEffect(() => {
    if (!renderer.render) {
      setResult({ status: "error", message: `${renderer.label} diagrams are not supported yet.` });
      return;
    }
    let cancelled = false;
    const abortController = new AbortController();
    setResult({ status: "rendering" });
    renderer
      .render(source, diagramElementId(`diagram-${reactId}`, source), abortController.signal)
      .then(({ document, frameStyle }) => {
        if (!cancelled) setResult({ status: "rendered", document, frameStyle });
      })
      .catch((error: unknown) => {
        if (!cancelled) setResult({ status: "error", message: diagramErrorMessage(renderer.label, error) });
      });
    return () => {
      cancelled = true;
      abortController.abort();
    };
  }, [reactId, renderer, source]);

  if (result.status === "error") {
    return <HighlightedCodeBlock language={language} source={source} diagramError={result.message} />;
  }

  return (
    <DiagramFrame label={renderer.label} language={language} source={source}>
      {result.status === "rendering" ? (
        <div className="px-3 py-4 font-mono text-meta text-fg-mute">Rendering {renderer.label} diagram...</div>
      ) : (
        <SvgDiagramFrame document={result.document} frameStyle={result.frameStyle} label={renderer.label} />
      )}
    </DiagramFrame>
  );
}

function isCompletedDiagramBlock(text: string, node: ExtraProps["node"]): boolean {
  const start = node?.position?.start.offset;
  const end = node?.position?.end.offset;
  if (start === undefined || end === undefined) return false;
  const block = text.slice(start, end);
  const open = /^ {0,3}(`{3,}|~{3,})[^\n]*\n/.exec(block)?.[1];
  if (!open) return false;
  const closing = block.slice(block.lastIndexOf("\n") + 1).replace(/^\s*(?:>\s*)*/, "").trim();
  return closing.length >= open.length && closing === open.charAt(0).repeat(closing.length);
}

function isAbsoluteHttpUrl(href: string): boolean {
  if (!/^https?:\/\//i.test(href)) return false;
  try {
    const url = new URL(href);
    return (url.protocol === "http:" || url.protocol === "https:") && url.hostname.length > 0;
  } catch {
    return false;
  }
}

function markdownUrlTransform(value: string): string {
  if (
    value.toLowerCase().startsWith("vtb://") ||
    !/^[a-z][a-z0-9+.-]*:/i.test(value) ||
    /^[A-Za-z]:[\\/]/.test(value) ||
    isLocalFileLocation(value)
  ) {
    return value;
  }
  return defaultUrlTransform(value);
}

function extractNodeText(node: ReactNode): string {
  if (typeof node === "string") return node;
  if (typeof node === "number") return String(node);
  if (Array.isArray(node)) return node.map(extractNodeText).join("");
  return "";
}

function ExternalMarkdownLink({ href, children, ...props }: ComponentPropsWithoutRef<"a"> & { href: string }) {
  return (
    <a
      className="cursor-pointer text-[var(--link-fg)] underline decoration-current/30 hover:decoration-current"
      {...props}
      href={href} target="_blank" rel="noopener noreferrer"
      data-testid="external-url-link" data-actionable-reference="external-url" data-external-url={href}
      onClick={(event) => {
        if (event.defaultPrevented || event.button !== 0) return;
        event.preventDefault();
        event.stopPropagation();
        void openUrl(href).catch((error: unknown) => { console.error("Could not open external URL:", error); });
      }}
    >
      {children}
    </a>
  );
}

function MarkdownLink({ children, href, node, ...props }: ComponentPropsWithoutRef<"a"> & ExtraProps) {
  void node;
  const inert = <a {...props} className="text-[var(--link-fg)] underline decoration-current/30">{children}</a>;
  if (!href) return inert;
  if (href.toLowerCase().startsWith("vtb://")) {
    const vtbTarget = parseVtbEntityHref(href);
    return vtbTarget ? (
      <VtbEntityMarkdownLink target={vtbTarget}>{children}</VtbEntityMarkdownLink>
    ) : (
      <span data-testid="vtb-entity-link-fallback" className="text-fg">{children ?? href}</span>
    );
  }
  if (isAbsoluteHttpUrl(href)) return <ExternalMarkdownLink href={href} {...props}>{children}</ExternalMarkdownLink>;
  return <MarkdownFileReference destination={href} syntax="link" fallback={inert}>{children}</MarkdownFileReference>;
}

function renderDiagramBlock(language: string, source: string, renderer: DiagramRenderer) {
  if (renderer.kind === "component") {
    const DiagramComponent = renderer.component;
    return (
      <DiagramFrame key={`${language}:${source}`} label={renderer.label} language={language} source={source} hideLabel={renderer.titled ?? false}>
        <DiagramComponent source={source} />
      </DiagramFrame>
    );
  }
  return <DiagramBlock language={language} source={source} renderer={renderer} />;
}

function formatCodeText(language: string, children: ReactNode): string {
  const raw = extractNodeText(children).replace(/\n$/, "");
  return language === "json" ? (tryPrettyPrintJson(raw) ?? raw) : raw;
}

function MarkdownCode({ className, children, node, ...props }: ComponentPropsWithoutRef<"code"> & ExtraProps) {
  const text = useContext(MarkdownRenderContext);
  const language = /language-(\w+)/.exec(className ?? "")?.[1]?.toLowerCase() ?? "text";
  const codeString = formatCodeText(language, children);

  if (className || codeString.includes("\n")) {
    const renderer = diagramRenderers[language];
    if (renderer && isCompletedDiagramBlock(text, node)) return renderDiagramBlock(language, codeString, renderer);
    return <HighlightedCodeBlock language={language} source={codeString} />;
  }

  const fallback = (
    <code className="rounded-[var(--radius-md)] bg-[var(--inline-code-bg)] px-1.5 py-0.5 font-mono text-secondary text-[var(--inline-code-fg)]" {...props}>
      {children}
    </code>
  );
  return <MarkdownFileReference destination={codeString} syntax="inline" fallback={fallback}>{children}</MarkdownFileReference>;
}

function MarkdownSpan({ children, node, ...props }: ComponentPropsWithoutRef<"span"> & ExtraProps) {
  if (node?.properties.dataMath === undefined) return <span {...props}>{children}</span>;
  const source = <span className="whitespace-pre-wrap wrap-anywhere">{children}</span>;
  return (
    <Suspense fallback={source}>
      <MarkdownMath source={extractNodeText(children)} fallback={source} />
    </Suspense>
  );
}

type StyledTag =
  | "p" | "h1" | "h2" | "h3" | "h4" | "ul" | "ol" | "li"
  | "blockquote" | "thead" | "th" | "td" | "hr" | "strong" | "em";

function styled<K extends StyledTag>(Tag: K, className: string) {
  return ({ node, ...props }: ComponentPropsWithoutRef<K> & ExtraProps) => {
    void node;
    return createElement(Tag, { ...props, className });
  };
}

const markdownComponents: Components = {
  p: styled("p", "mb-2 text-content leading-relaxed text-fg antialiased last:mb-0"),
  h1: styled("h1", "mb-3 mt-4 text-xl font-bold text-fg first:mt-0"),
  h2: styled("h2", "mb-2 mt-3 text-lg font-semibold text-fg first:mt-0"),
  h3: styled("h3", "mb-2 mt-3 text-content font-semibold text-fg first:mt-0"),
  h4: styled("h4", "mb-1 mt-2 text-content font-semibold text-fg first:mt-0"),
  ul: styled("ul", "mb-2 ml-4 list-disc space-y-1 text-content text-fg"),
  ol: styled("ol", "mb-2 ml-4 list-decimal space-y-1 text-content text-fg"),
  li: styled("li", "leading-relaxed"),
  blockquote: styled("blockquote", "mb-2 border-l-2 border-accent/50 pl-3 text-fg-soft italic"),
  a: MarkdownLink,
  table: ({ node, children, ...props }) => {
    void node;
    return (
      <div className="mb-2 overflow-x-auto">
        <table className="w-full border-collapse text-content" {...props}>{children}</table>
      </div>
    );
  },
  thead: styled("thead", "border-b border-border"),
  th: styled("th", "px-3 py-1.5 text-left text-secondary font-medium text-fg-soft"),
  td: styled("td", "border-t border-border/50 px-3 py-1.5 text-fg"),
  hr: styled("hr", "my-3 border-border"),
  strong: styled("strong", "font-semibold text-fg"),
  em: styled("em", "font-serif italic text-[var(--color-fg)]"),
  code: MarkdownCode,
  span: MarkdownSpan,
};

function convertElixirMapToJson(source: string): string {
  return source.replace(/"(?:\\.|[^"\\])*"|%\{|=>|⇒/g, (match) =>
    match[0] === '"' ? match : match === "%{" ? "{" : ":"
  );
}

function tryPrettyPrintJson(source: string): string | null {
  const trimmed = source.trim();
  const first = trimmed.charAt(0);
  if (!trimmed || (first !== "{" && first !== "[" && !(first === "%" && trimmed.charAt(1) === "{"))) {
    return null;
  }
  try {
    return JSON.stringify(JSON.parse(convertElixirMapToJson(trimmed)), null, 2);
  } catch {
    return null;
  }
}

/** Plain tool output, rendered in full with JSON pretty-printed when possible. */
export const PlainTextContent = memo(function PlainTextContent({ text }: { text: string }) {
  return <>{tryPrettyPrintJson(text) ?? text}</>;
});

const OPEN_TO_CLOSE: Partial<Record<string, string>> = { "{": "}", "[": "]" };
const BRACKET_DELTA: Partial<Record<string, number>> = { "{": 1, "[": 1, "}": -1, "]": -1 };

function skipJsonString(text: string, start: number): number {
  for (let i = start + 1; i < text.length; i++) {
    if (text.charAt(i) === "\\") i++;
    else if (text.charAt(i) === '"') return i;
  }
  return text.length;
}

function findBalancedJsonEnd(text: string, start: number): number | null {
  const close = OPEN_TO_CLOSE[text.charAt(start)];
  if (!close) return null;
  let depth = 0;
  for (let i = start; i < text.length; i++) {
    const c = text.charAt(i);
    if (c === '"') {
      i = skipJsonString(text, i);
      continue;
    }
    const delta = BRACKET_DELTA[c];
    if (!delta) continue;
    depth += delta;
    if (depth === 0) return c === close ? i + 1 : null;
    if (depth < 0) return null;
  }
  return null;
}

function isPrettyPrintable(value: unknown): boolean {
  if (Array.isArray(value)) return value.length > 0;
  return typeof value === "object" && value !== null && Object.keys(value).length > 0;
}

const MIN_INLINE_JSON_LENGTH = 10;

function isClosingFence(marker: string, rest: string, inFence: string): boolean {
  return marker.charAt(0) === inFence.charAt(0) && marker.length >= inFence.length && rest.trim().length === 0;
}

function matchFenceLine(
  text: string, index: number, inFence: string | null
): { consumed: string; nextFence: string | null } | null {
  if (index !== 0 && text.charAt(index - 1) !== "\n") return null;
  const match = /^ {0,3}(`{3,}|~{3,})([^\n]*)(?:\n|$)/.exec(text.slice(index));
  const marker = match?.at(1);
  if (!match || !marker) return null;
  if (inFence && !isClosingFence(marker, match.at(2) ?? "", inFence)) return null;
  return { consumed: match[0], nextFence: inFence ? null : marker };
}

function tryFormatInlineJson(text: string, index: number): { end: number; formatted: string } | null {
  if (!OPEN_TO_CLOSE[text.charAt(index)]) return null;
  const end = findBalancedJsonEnd(text, index);
  if (end === null || end - index < MIN_INLINE_JSON_LENGTH) return null;
  try {
    const parsed: unknown = JSON.parse(text.slice(index, end));
    if (!isPrettyPrintable(parsed)) return null;
    return { end, formatted: JSON.stringify(parsed, null, 2) };
  } catch {
    return null;
  }
}

function jsonFencePrefix(result: string): string {
  if (result.endsWith("\n\n")) return "";
  return result.endsWith("\n") || result.length === 0 ? "\n" : "\n\n";
}

/** The end of a code span or equation at `index`, whose brackets are not JSON. */
function literalSpanEnd(text: string, index: number): number | null {
  if (text.charAt(index) !== "`") return matchMath(text, index)?.end ?? null;
  const end = text.indexOf("`", index + 1);
  return end === -1 ? null : end + 1;
}

function formatInlineJsonBlocks(text: string): string {
  const bare = tryPrettyPrintJson(text);
  if (bare !== null) return "```json\n" + bare + "\n```";

  let result = "";
  let i = 0;
  let inFence: string | null = null;
  while (i < text.length) {
    const fence = matchFenceLine(text, i, inFence);
    if (fence) {
      result += fence.consumed;
      i += fence.consumed.length;
      inFence = fence.nextFence;
      continue;
    }
    const literalEnd = inFence ? null : literalSpanEnd(text, i);
    if (literalEnd !== null) {
      result += text.slice(i, literalEnd);
      i = literalEnd;
      continue;
    }
    const inlineJson = inFence ? null : tryFormatInlineJson(text, i);
    if (inlineJson) {
      result += `${jsonFencePrefix(result)}\`\`\`json\n${inlineJson.formatted}\n\`\`\`\n\n`;
      i = inlineJson.end;
      continue;
    }
    result += text.charAt(i);
    i++;
  }
  return result;
}

export const MarkdownContent = memo(function MarkdownContent({
  text, projectPath, referenceReplyId,
}: MarkdownContentProps) {
  const inherited = useContext(MarkdownProjectContext);
  const effectiveProjectPath = projectPath ?? inherited.projectPath;
  const effectiveRoots = projectPath ? [projectPath] : inherited.roots;
  const prepared = useMemo(() => formatInlineJsonBlocks(text), [text]);
  const plugins = useMemo<Options["remarkPlugins"]>(
    () => mayContainMath(prepared) ? [...remarkPlugins, [remarkChatMath, prepared]] : remarkPlugins,
    [prepared]
  );

  return (
    <div className="markdown-content" data-testid="markdown-content">
      <MarkdownRenderContext.Provider value={prepared}>
        <MarkdownFileReferences {...(referenceReplyId !== undefined ? { replyId: referenceReplyId } : {})} projectPath={effectiveProjectPath} roots={effectiveRoots}>
          <Markdown remarkPlugins={plugins} components={markdownComponents} urlTransform={markdownUrlTransform}>
            {prepared}
          </Markdown>
        </MarkdownFileReferences>
      </MarkdownRenderContext.Provider>
    </div>
  );
});
