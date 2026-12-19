import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useUIStore } from "../../stores/uiStore";
import { NEAR_VIEWPORT_DWELL_MS } from "../../hooks/useNearViewport";
import { VtbEntityCopyProvider } from "./VtbEntityLink";
import { MarkdownContent, PlainTextContent } from "./MarkdownContent";
import { FileReferenceNavigationContext } from "./FileReferenceNavigationContext";

const requestMermaidSvgMock = vi.hoisted(() => vi.fn());
const loadWorktreeChangesMock = vi.hoisted(() => vi.fn());
const graphvizMock = vi.hoisted(() => ({ dot: vi.fn() }));
const loadGraphvizMock = vi.hoisted(() => vi.fn());
const openerMock = vi.hoisted(() => ({ openUrl: vi.fn() }));

vi.mock("../../mermaid/requestMermaidSvg", () => ({ requestMermaidSvg: requestMermaidSvgMock }));
vi.mock("../../utils/graphviz", () => ({ loadGraphviz: loadGraphvizMock }));
vi.mock("@tauri-apps/plugin-opener", () => openerMock);
vi.mock("../../bindings", () => ({
  commands: { loadWorktreeChanges: loadWorktreeChangesMock, listArtifactPresentations: vi.fn().mockResolvedValue({ status: "ok", data: [] }) },
}));
vi.mock("./CodeSnippet", () => ({
  default: ({ language, source }: { language: string; source: string }) => (
    <div data-testid="code-snippet" data-language={language}><code>{source}</code></div>
  ),
}));

Element.prototype.scrollIntoView = vi.fn();

const BASE_SHA = "a".repeat(40);
const TARGET_SHA = "b".repeat(40);
const callNode = (label: string, line: number) => ({ label, path: "src/calls.ts", line });
const fence = (lang: string, payload: unknown) => `\`\`\`${lang}\n${JSON.stringify(payload)}\n\`\`\``;

function must<T>(value: T | null | undefined, label = "value"): T {
  if (value === null || value === undefined) throw new Error(`Expected ${label} to be present`);
  return value;
}

function expectNoLengthControls() {
  expect(screen.queryByRole("button", { name: /Show (full content|more|less)/ })).toBeNull();
}

function codeText(container: HTMLElement): string {
  return must(container.querySelector("code"), "code element").textContent;
}

describe("MarkdownContent", () => {
  beforeEach(() => {
    useUIStore.getState().resetEntityPanel();
    openerMock.openUrl.mockReset().mockResolvedValue(undefined);
    requestMermaidSvgMock.mockReset().mockResolvedValue(
      '<svg viewBox="0 0 100 40" style="max-width: 50px;" onload="alert(1)"><text>A --&gt; B</text><script>alert("x")</script></svg>'
    );
    graphvizMock.dot.mockReset().mockReturnValue('<svg viewBox="0 0 120 60"><title>a</title><title>b</title></svg>');
    loadGraphvizMock.mockReset().mockResolvedValue(graphvizMock);
    loadWorktreeChangesMock.mockClear();
  });

  afterEach(() => {
    cleanup();
    useUIStore.getState().resetEntityPanel();
    document.documentElement.classList.remove("light");
  });

  describe("call diagrams and diagram blocks", () => {
    it("renders a call tree with relationship labels, status, and expandable branches", () => {
      render(
        <MarkdownContent
          text={fence("calltree", {
            snapshot: "working-tree",
            direction: "incoming",
            root: {
              ...callNode("dispatch", 5),
              children: [{
                ...callNode("QueuePanel", 8),
                relationship: "render",
                certainty: "dynamic",
                children: [callNode("subscribe", 9)],
              }],
            },
            incomplete: "The listener is chosen at runtime.",
          })}
        />
      );
      expect(screen.getByText("Call tree")).toBeInTheDocument();
      expect(screen.getByText("incoming · Working tree at time of answer")).toBeInTheDocument();
      expect(screen.getByText("render")).toBeInTheDocument();
      expect(screen.getByText("dynamic")).toBeInTheDocument();
      expect(screen.getByRole("status")).toHaveTextContent("The listener is chosen at runtime.");
      const [outer, inner] = screen.getAllByText("1 branch");
      expect(must(outer).closest("details")).toHaveAttribute("open");
      expect(must(inner).closest("details")).not.toHaveAttribute("open");
      fireEvent.click(must(inner));
      expect(must(inner).closest("details")).toHaveAttribute("open");
    });

    it("groups call changes by enclosing function and navigates on demand", () => {
      const navigate = vi.fn();
      render(
        <FileReferenceNavigationContext.Provider value={navigate}>
          <MarkdownContent
            projectPath="/repo"
            text={fence("calldiff", {
              base: BASE_SHA, target: TARGET_SHA,
              rows: [{
                old: callNode("submitOrder", 1),
                new: callNode("submitOrder", 2),
                children: [{ old: callNode("oldCall", 2), new: callNode("newCall", 3) }],
              }],
            })}
          />
        </FileReferenceNavigationContext.Provider>
      );
      const group = screen.getByRole("region", { name: "submitOrder" });
      expect(group.querySelectorAll("[data-root]")).toHaveLength(2);
      expect(screen.getByText("oldCall").closest("[data-change]")).toHaveAttribute("data-change", "removed");
      expect(screen.getByText("newCall").closest("[data-change]")).toHaveAttribute("data-change", "added");
      expect(loadWorktreeChangesMock).not.toHaveBeenCalled();

      const oldBtn = screen.getByRole("button", { name: "oldCall" });
      expect(oldBtn).toHaveAttribute("title", "src/calls.ts:2");
      expect(screen.queryByText("src/calls.ts:2")).not.toBeInTheDocument();
      fireEvent.click(oldBtn);
      expect(navigate).toHaveBeenLastCalledWith({
        root: "/repo", path: "src/calls.ts", line: 2, column: null, commit: BASE_SHA,
      });
      fireEvent.click(screen.getByRole("button", { name: "newCall" }));
      expect(navigate).toHaveBeenLastCalledWith({
        root: "/repo", path: "src/calls.ts", line: 3, column: null, commit: TARGET_SHA,
      });
    });

    it("rejects malformed call diffs, outside paths, and incomplete calltree fences", () => {
      const { rerender } = render(
        <MarkdownContent
          projectPath="/repo"
          text={fence("calldiff", {
            base: BASE_SHA, target: TARGET_SHA,
            rows: [{ old: callNode("oldCall", 2), new: callNode("newCall", 3) }],
          })}
        />
      );
      expect(screen.getByRole("alert")).toHaveTextContent("Each enclosing function needs its call changes");

      rerender(<MarkdownContent projectPath="/repo" text={fence("calldiff", { base: BASE_SHA, target: TARGET_SHA, functions: ["submitOrder"] })} />);
      expect(screen.getByRole("alert")).toHaveTextContent("A call diff needs enclosing functions");
      expect(loadWorktreeChangesMock).not.toHaveBeenCalled();

      const badTree = fence("calltree", { snapshot: BASE_SHA, root: { ...callNode("root", 1), path: "../outside.ts" } });
      rerender(<MarkdownContent text={badTree.slice(0, -3)} />);
      expect(screen.queryByText("Call tree")).not.toBeInTheDocument();
      rerender(<MarkdownContent text={badTree} />);
      expect(screen.getByRole("alert")).toHaveTextContent("Source paths must be relative to the checkout.");
    });

    it.each([
      ["mermaid", "graph TD\n  A --> B", "Mermaid"],
      ["dot", "digraph { a -> b }", "DOT"],
    ])("wraps %s diagrams in a resizable block with cinema mode", async (language, body, label) => {
      render(<MarkdownContent text={`\`\`\`${language}\n${body}\n\`\`\``} />);
      const frame = await screen.findByTitle(`${label} diagram`);
      expect(screen.getByRole("region", { name: `${label} diagram` })).toContainElement(frame);
      const separator = screen.getByRole("separator", { name: `${label} diagram height` });
      fireEvent.keyDown(separator, { key: "End" });
      expect(frame).toHaveStyle({ flex: "1 1 0" });
      expect(frame.getAttribute("srcdoc")).toContain("height: 100% !important");

      fireEvent.click(screen.getByRole("button", { name: `Open ${label} diagram in cinema mode` }));
      expect(screen.getByRole("dialog", { name: `${label} diagram, cinema mode` })).toContainElement(frame);
      fireEvent.click(screen.getByRole("button", { name: "Close cinema mode" }));
      fireEvent.click(screen.getByRole("button", { name: `Reset ${label} diagram size` }));
    });

    it("wraps call trees and statecharts in resizable blocks without duplicate chrome", () => {
      render(
        <MarkdownContent
          text={[
            fence("calltree", { snapshot: "working-tree", direction: "incoming", root: { ...callNode("dispatch", 5), children: [] } }),
            fence("statechart", { id: "delivery", initial: "Work", states: { Work: { on: { DONE: "Done" } }, Done: { type: "final" } } }),
          ].join("\n\n")}
        />
      );
      for (const label of ["Call tree", "Statechart"]) {
        expect(screen.getByRole("region", { name: `${label} diagram` })).toBeInTheDocument();
        expect(screen.getByRole("button", { name: `Open ${label} diagram in cinema mode` })).toBeInTheDocument();
      }
      expect(screen.getAllByText("Call tree")).toHaveLength(1);
      expect(screen.queryByRole("separator", { name: "Resize statechart" })).toBeNull();
    });
  });

  describe("markdown typography, structure, and GFM", () => {
    it.each([
      ["# Main Title", "Main Title", "H1", ["text-xl", "font-bold"]],
      ["## Section Title", "Section Title", "H2", ["font-semibold"]],
      ["### Subsection", "Subsection", "H3", ["font-semibold"]],
      ["#### Detail", "Detail", "H4", ["font-semibold"]],
      ["Hello world", "Hello world", "P", ["leading-relaxed"]],
      ["This is **bold** text", "bold", "STRONG", ["font-semibold"]],
      ["This is *emphasised* text", "emphasised", "EM", ["font-serif", "italic", "text-[var(--color-fg)]"]],
      ["Use `console.log()` here", "console.log()", "CODE", ["font-mono", "text-[var(--inline-code-fg)]", "bg-[var(--inline-code-bg)]"]],
      ["This is ~~deleted~~ text", "deleted", "DEL", []],
    ])("renders %s with expected tag and classes", (input, text, tag, classes) => {
      render(<MarkdownContent text={input} />);
      expect(screen.getByTestId("markdown-content")).toBeInTheDocument();
      const el = screen.getByText(text);
      expect(el.tagName).toBe(tag);
      for (const cls of classes) expect(el.className).toContain(cls);
      if (tag === "EM") expect(el.className).not.toContain("var(--color-accent)");
    });

    it("renders lists, blockquotes, horizontal rules, GFM tables, and task lists", () => {
      const md = [
        "- Item one\n- Item two",
        "1. First\n2. Second",
        "> Quoted line",
        "---",
        "| Name | Value |\n| --- | --- |\n| Alpha | 1 |",
        "- [x] Done\n- [ ] Not done",
      ].join("\n\n");
      const { container } = render(<MarkdownContent text={md} />);

      expect(must(screen.getByText("Item one").closest("ul")).className).toContain("list-disc");
      expect(must(screen.getByText("First").closest("ol")).className).toContain("list-decimal");
      const quote = must(screen.getByText("Quoted line").closest("blockquote"));
      expect(quote.className).toContain("border-l-2");
      expect(quote.className).toContain("italic");
      expect(must(container.querySelector("hr")).className).toContain("border-border");
      expect(screen.getByText("Name").tagName).toBe("TH");
      expect(screen.getByText("Name").className).toContain("font-medium");
      expect(screen.getByText("Alpha").tagName).toBe("TD");
      expect(screen.getByText("Done")).toBeInTheDocument();
      expect(screen.getByText("Not done")).toBeInTheDocument();
    });
  });

  describe("links and entity references", () => {
    it.each(["task", "epic", "ticket", "workflow", "step", "artifact"])(
      "copies full %s target regardless of markdown label formatting",
      async (type) => {
        const id = "860cde1b-9093-42ff-a19d-7453f3b7891b";
        const user = userEvent.setup();
        const writeText = vi.spyOn(navigator.clipboard, "writeText").mockResolvedValue();
        const { rerender } = render(<span />);
        for (const label of ["A descriptive title", id.slice(0, 8), `\`${id.slice(0, 8)}\``]) {
          rerender(<VtbEntityCopyProvider><MarkdownContent text={`[${label}](vtb://${type}/${id})`} /></VtbEntityCopyProvider>);
          await user.click(screen.getByRole("button"));
          expect(writeText).toHaveBeenLastCalledWith(id);
          expect(useUIStore.getState().project.selection).toBeNull();
          expect(screen.getByRole("link")).toHaveTextContent(label.replace(/`/g, ""));
        }
        expect(writeText).toHaveBeenCalledTimes(3);
      }
    );

    it("handles entity navigation, escaped labels, fallback links, and copy exclusion", async () => {
      const user = userEvent.setup();
      const taskId = "03111754-4769-47c1-a64c-078d73554af8";
      const artifactId = "9b7c1a52-1f0e-4f43-a0c7-2b8d7e6b1c10";
      const { rerender } = render(
        <MarkdownContent text={`Artifact [report](vtb://artifact/${artifactId}) for [Ship \\[it\\] \\*now\\*](vtb://task/${taskId}) and [run](vtb://taskrun/abc).`} />
      );
      const [artifact, task] = screen.getAllByTestId("vtb-entity-link");
      expect(must(artifact)).toHaveAttribute("data-vtb-route", `/artifacts?artifactId=${artifactId}`);
      expect(must(task)).toHaveTextContent("Ship [it] *now*");
      expect(screen.getByTestId("vtb-entity-link-fallback")).toHaveTextContent("run");

      await user.click(must(task));
      expect(useUIStore.getState().project.selection).toEqual({ type: "task", taskId, target: { kind: "selected" } });

      rerender(
        <VtbEntityCopyProvider>
          <MarkdownContent text={'[Docs](https://example.com) `860cde1b`\n\n```text\n[Ticket](vtb://ticket/full-id)\n```\n\n[Project](vtb://project/pid)'} />
        </VtbEntityCopyProvider>
      );
      expect(screen.queryByRole("button")).not.toBeInTheDocument();
      expect(await screen.findByTestId("code-snippet")).toHaveTextContent("[Ticket](vtb://ticket/full-id)");
    });

    it("preserves link and inline code styling and resolves local file references", () => {
      render(
        <MarkdownContent
          projectPath="/repo"
          text="See [docs](https://example.com), [`useStore`](https://example.com/api), [`fdf310ee`](vtb://ticket/fdf310ee-2189-4ca5-adeb-26b93bc918c2), `src/main.rs:12:4`, `src/lib.rs:L20-24`, and `../private.rs`."
        />
      );
      for (const link of screen.getAllByTestId("external-url-link")) {
        expect(link.className).toContain("text-[var(--link-fg)]");
        expect(link.className).not.toMatch(/(^|\s)text-accent(\s|$)/);
      }
      for (const symbol of ["useStore", "fdf310ee"]) {
        const code = screen.getByText(symbol);
        expect(code.tagName).toBe("CODE");
        expect(code.className).toContain("text-[var(--inline-code-fg)]");
        expect(code.className).toContain("bg-[var(--inline-code-bg)]");
      }
      const fileLinks = screen.getAllByTestId("local-file-reference-link");
      expect(fileLinks).toHaveLength(2);
      expect(must(fileLinks[0])).toHaveAttribute("data-file-path", "src/main.rs");
      expect(must(fileLinks[0])).toHaveAttribute("data-file-line", "12");
      expect(must(fileLinks[0])).toHaveAttribute("data-file-column", "4");
      expect(must(fileLinks[0]).className).toContain("text-[var(--inline-code-fg)]");
      expect(must(fileLinks[1])).toHaveAttribute("data-file-path", "src/lib.rs");
      expect(must(fileLinks[1])).toHaveAttribute("data-file-line", "20");
      expect(screen.getByText("../private.rs").tagName).toBe("CODE");
    });

    it.each([
      ["HTTPS", "https://example.com/path?q=value"],
      ["HTTP", "http://example.com/path"],
    ])("opens absolute %s links via system opener on primary and modified clicks", async (label, href) => {
      const user = userEvent.setup();
      render(<MarkdownContent text={`Visit [${label}](${href})`} />);
      const link = screen.getByTestId("external-url-link");
      expect(link).toHaveAttribute("href", href);
      expect(link).toHaveAttribute("target", "_blank");
      expect(link).toHaveAttribute("rel", "noopener noreferrer");
      expect(link).toHaveAttribute("data-actionable-reference", "external-url");

      await user.click(link);
      fireEvent.click(link, { button: 0, metaKey: true });
      expect(openerMock.openUrl).toHaveBeenCalledTimes(2);
      expect(openerMock.openUrl).toHaveBeenCalledWith(href);
    });

    it.each([
      ["relative", "/tasks/123"],
      ["file", "file:///tmp/private.txt"],
      ["mailto", "mailto:user@example.com"],
      ["tel", "tel:+123456789"],
      ["custom", "vertebrae://task/123"],
      ["javascript", "javascript:alert(1)"],
    ])("renders %s links without an actionable href", (label, href) => {
      render(<MarkdownContent text={`Visit [${label}](${href})`} />);
      const link = screen.getByText(label);
      expect(link.tagName).toBe("A");
      expect(link).not.toHaveAttribute("href");
      expect(link).not.toHaveAttribute("target");
      expect(link).not.toHaveAttribute("rel");
    });
  });

  describe("code blocks, viewport highlighting, and large content", () => {
    it("defers syntax highlighting until near viewport dwell elapses", async () => {
      const callbacks: IntersectionObserverCallback[] = [];
      vi.stubGlobal("IntersectionObserver", class {
        constructor(cb: IntersectionObserverCallback) { callbacks.push(cb); }
        observe() {}
        unobserve() {}
        disconnect() {}
      });
      vi.useFakeTimers();
      const rect = vi.spyOn(Element.prototype, "getBoundingClientRect").mockReturnValue({ top: 50_000, bottom: 50_100 } as DOMRect);
      try {
        const { container } = render(<MarkdownContent text={"```ts\nconst far = true;\n```"} />);
        expect(screen.queryByTestId("code-snippet")).toBeNull();
        const plain = must(container.querySelector("code"));
        expect(plain.textContent).toBe("const far = true;");
        const body = must(must(plain.parentElement).parentElement);
        act(() => {
          for (const cb of callbacks) {
            cb([{ target: body, isIntersecting: true }] as unknown as IntersectionObserverEntry[], {} as IntersectionObserver);
          }
        });
        expect(screen.queryByTestId("code-snippet")).toBeNull();
        act(() => { vi.advanceTimersByTime(NEAR_VIEWPORT_DWELL_MS); });
        vi.useRealTimers();
        expect(await screen.findByTestId("code-snippet")).toHaveTextContent("const far = true;");
      } finally {
        rect.mockRestore();
        vi.useRealTimers();
        vi.unstubAllGlobals();
      }
    });

    it("renders fenced code with/without language labels and exact multi-line content", async () => {
      const { container, rerender } = render(<MarkdownContent text={"```typescript\nline1\nline2\n```"} />);
      expect(screen.getByText("typescript")).toBeInTheDocument();
      const snippet = await screen.findByTestId("code-snippet");
      expect(snippet).toHaveAttribute("data-language", "typescript");
      expect(snippet.textContent).toBe("line1\nline2");

      rerender(<MarkdownContent text={"```\nplain code\n```"} />);
      expect(screen.getByText("plain code")).toBeInTheDocument();
      expect(container.querySelector(".text-fg-mute")).toBeNull();
    });

    it("renders large markdown, code, and streamed content in full without length controls", () => {
      const large = `# Heading\n\n${"line\n".repeat(250)}\n\`src/main.rs:42\`\n\n[docs](https://example.com/docs)\n\n\`\`\`rust\n${"fn a() {}\n".repeat(400)}fn tail() {}\n\`\`\``;
      const { container, rerender } = render(<MarkdownContent projectPath="/repo" text={large} />);
      expect(screen.getByRole("heading", { name: "Heading" })).toBeInTheDocument();
      expect(screen.getByTestId("local-file-reference-link")).toHaveAttribute("data-file-line", "42");
      expect(screen.getByTestId("external-url-link")).toHaveAttribute("rel", "noopener noreferrer");
      expect(codeText(container)).toContain("fn tail() {}");
      expectNoLengthControls();

      let streamed = "";
      for (let i = 0; i < 60; i++) {
        streamed += `streamed line ${String(i)}\n\n`;
        rerender(<MarkdownContent text={streamed} />);
      }
      expect(screen.getByText("streamed line 0")).toBeInTheDocument();
      expect(screen.getByText("streamed line 59")).toBeInTheDocument();
      expectNoLengthControls();
    });
  });

  describe("SVG diagrams (Mermaid and DOT) and streaming", () => {
    it("renders sanitized Mermaid SVG, stays responsive while pending, and aborts on unmount", async () => {
      let finishRender: (svg: string) => void = () => undefined;
      requestMermaidSvgMock.mockReturnValueOnce(new Promise<string>((resolve) => { finishRender = resolve; }));

      const { unmount } = render(
        <><MarkdownContent text={"```mermaid\ngraph TD\n  A --> B\n```"} /><MarkdownContent text="Other session stays interactive." /></>
      );
      await waitFor(() => { expect(requestMermaidSvgMock).toHaveBeenCalled(); });
      expect(screen.getByText("Rendering Mermaid diagram...")).toBeInTheDocument();
      expect(screen.getByText("Other session stays interactive.")).toBeInTheDocument();

      finishRender(
        '<svg viewBox="0 0 100 40" style="max-width: 50px;" onload="alert(1)"><text>A</text><script>alert(1)</script></svg>'
      );
      const frame = await screen.findByTitle("Mermaid diagram");
      expect(frame).toHaveAttribute("sandbox", "");
      expect(frame).toHaveClass("overflow-hidden");
      expect(frame).toHaveStyle({ aspectRatio: "100 / 40", maxWidth: "50px" });
      expect(frame.getAttribute("srcdoc")).toContain("<svg");
      expect(frame.getAttribute("srcdoc")).not.toContain("<script>");
      expect(frame.getAttribute("srcdoc")).not.toContain("onload");
      expect(screen.queryByTestId("diagram-fallback")).toBeNull();
      unmount();

      requestMermaidSvgMock.mockReturnValueOnce(new Promise(() => undefined));
      const pending = render(<MarkdownContent text={"```mermaid\ngraph TD\n  A --> B\n```"} />);
      await waitFor(() => { expect(requestMermaidSvgMock).toHaveBeenCalledTimes(2); });
      const callArgs = must(requestMermaidSvgMock.mock.calls[1]);
      const signal = callArgs[2] as AbortSignal;
      pending.unmount();
      expect(signal.aborted).toBe(true);
    });

    it.each(["dot", "graphviz"])("renders completed %s fence and sanitizes untrusted SVG", async (lang) => {
      graphvizMock.dot.mockReturnValueOnce(`
        <svg xmlns:xlink="http://www.w3.org/1999/xlink" width="240pt" height="120pt" viewBox="-12 4 240 120" onload="alert(1)">
          <defs><path id="safe-shape" d="M0 0h10v10z" /></defs>
          <use href="#safe-shape" />
          <a href="https://attacker.example/" xlink:href="javascript:alert(2)" onclick="alert(3)"><text>link</text></a>
          <image href="https://attacker.example/i.svg" src="data:text/html,bad" />
          <path d="M0 0h10" onmouseover="alert(5)" style="fill: url(https://attacker.example/f.svg)" />
          <script>alert(6)</script><foreignObject><div>unsafe</div></foreignObject>
        </svg>
      `);
      render(<MarkdownContent text={`\`\`\`${lang}\ndigraph { a -> b; }\n\`\`\``} />);
      const frame = await screen.findByTitle("DOT diagram");
      expect(frame).toHaveAttribute("sandbox", "");
      expect(frame).toHaveStyle({ aspectRatio: "240 / 120" });
      const srcDoc = must(frame.getAttribute("srcdoc"));
      expect(srcDoc).toContain('href="#safe-shape"');
      expect(srcDoc).toContain("default-src 'none'");
      expect(srcDoc).not.toMatch(/attacker\.example|javascript:|data:text\/html|on(?:load|click|mouseover)=|<script\b|<foreignobject\b/i);
    });

    it("falls back to SVG width/height when viewBox is unusable", async () => {
      graphvizMock.dot.mockReturnValueOnce('<svg width="180pt" height="90pt" viewBox="0 0 0 0"><title>g</title></svg>');
      render(<MarkdownContent text={"```dot\ndigraph { a -> b; }\n```"} />);
      const frame = await screen.findByTitle("DOT diagram");
      expect(frame).toHaveStyle({ aspectRatio: "180 / 90", maxWidth: "180px" });
    });

    it("falls back to highlighted source on Mermaid, DOT syntax, and Graphviz load errors", async () => {
      requestMermaidSvgMock.mockRejectedValueOnce(new Error("Parse error"));
      const { container, rerender } = render(<MarkdownContent text={"```mermaid\ngraph TD\n  A -- B\n```"} />);
      expect(await screen.findByText("Unable to render Mermaid diagram: Parse error")).toBeInTheDocument();
      expect(screen.getByTestId("diagram-fallback")).toBeInTheDocument();
      expect(codeText(container)).toBe("graph TD\n  A -- B");

      graphvizMock.dot.mockImplementationOnce(() => { throw new Error("syntax error"); });
      rerender(<MarkdownContent text={"```dot\ndigraph { a -> }\n```"} />);
      expect(await screen.findByText("Unable to render DOT diagram: syntax error")).toBeInTheDocument();
      expect(codeText(container)).toBe("digraph { a -> }");

      loadGraphvizMock.mockRejectedValueOnce(new Error("WASM load error"));
      rerender(<MarkdownContent text={"```dot\ndigraph { a -> b; }\n```"} />);
      expect(await screen.findByText("Unable to render DOT diagram: WASM load error")).toBeInTheDocument();
    });

    it("handles partial/unclosed fences and empty markdown without triggering diagram renderers", async () => {
      const { container, rerender } = render(<MarkdownContent text={"Here:\n```mermaid\ngraph TD\n  A -->"} />);
      await waitFor(() => { expect(requestMermaidSvgMock).not.toHaveBeenCalled(); });
      expect(screen.queryByTitle("Mermaid diagram")).toBeNull();
      expect(codeText(container)).toContain("graph TD");

      rerender(<MarkdownContent text={"Here:\n```dot\ndigraph { a ->"} />);
      await waitFor(() => { expect(loadGraphvizMock).not.toHaveBeenCalled(); });
      expect(screen.queryByTitle("DOT diagram")).toBeNull();

      rerender(<MarkdownContent text="This is **bold but not clo" />);
      expect(screen.getByTestId("markdown-content")).toBeInTheDocument();
      rerender(<MarkdownContent text="" />);
      expect(screen.getByTestId("markdown-content")).toBeInTheDocument();
    });
  });

  describe("JSON, Elixir map pretty-printing, and PlainTextContent", () => {
    it.each([
      ['Result: {"key":"value","nested":{"a":1,"b":2}} done.', ['"key": "value"', '"nested": {']],
      ['Got [{"id":1,"v":"a"},{"id":2,"v":"b"}] back.', ['"id": 1', '"v": "a"']],
      ['Result: {"label":"contains {nested} text","ok":true} after.', ['"label": "contains {nested} text"', '"ok": true']],
      ['```json\n%{"a" => 1, "b" => %{"c" => 2}}\n```', ['"a": 1', '"b": {', '"c": 2']],
      ['```json\n%{"a" ⇒ 1, "b" ⇒ %{"c" ⇒ 2}}\n```', ['"a": 1', '"c": 2']],
      ['%{"id" => "abc-123", "ok" => true, "n" => 42}', ['"id": "abc-123"', '"ok": true', '"n": 42']],
      ['```json\n{"comment": "a => b", "ok": true}\n```', ['"comment": "a => b"', '"ok": true']],
    ])("pretty-prints JSON/Elixir map payload: %s", (input, expected) => {
      const { container } = render(<MarkdownContent text={input} />);
      const rendered = codeText(container);
      for (const snippet of expected) expect(rendered).toContain(snippet);
      expect(rendered.split("\n").length).toBeGreaterThan(2);
    });

    it.each([
      ["non-JSON braces", "No json here, just words {and braces}.", 0],
      ["inline code JSON", 'Use `{"raw":"json"}` literally.', 0],
      ["empty JSON", "Got back {} or [].", 0],
      ["JS object literal", 'Template {name: "foo", id: bar} is not JSON.', 0],
      ["existing fence", '```json\n{"already":"fenced"}\n```\nFollow-up.', 1],
      ["multiple inline JSON", 'First {"a":1,"b":2} and second [{"x":10},{"x":20}] done.', 2],
    ])("handles %s with %i code block(s)", (_name, input, expectedPreCount) => {
      render(<MarkdownContent text={input} />);
      expect(screen.getByTestId("markdown-content").querySelectorAll("pre")).toHaveLength(expectedPreCount);
    });

    it("leaves Elixir atom-key maps untouched and pretty-prints JSON in PlainTextContent", () => {
      const { container } = render(<MarkdownContent text={"```json\n%{status: :ok, count: 3}\n```"} />);
      expect(codeText(container)).toContain("%{status: :ok, count: 3}");

      const plain = render(<PlainTextContent text='{"ok":true,"n":1}' />);
      expect(plain.container.textContent).toBe('{\n  "ok": true,\n  "n": 1\n}');
      plain.rerender(<PlainTextContent text="plain output" />);
      expect(plain.container.textContent).toBe("plain output");
    });
  });
});
