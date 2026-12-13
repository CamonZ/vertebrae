import { afterEach, beforeEach, describe, it, expect, vi } from "vitest";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { VtbEntityCopyProvider } from "./VtbEntityLink";
import { MarkdownContent } from "./MarkdownContent";
import { FileReferenceNavigationContext } from "./FileReferenceNavigationContext";
import { useEntityPanelStore } from "../../stores/entityPanelStore";
import { NEAR_VIEWPORT_DWELL_MS } from "../../hooks/useNearViewport";

const requestMermaidSvgMock = vi.hoisted(() => vi.fn());
const loadWorktreeChangesMock = vi.hoisted(() => vi.fn());

const graphvizMock = vi.hoisted(() => ({
  dot: vi.fn(),
}));

const loadGraphvizMock = vi.hoisted(() => vi.fn());

const openerMock = vi.hoisted(() => ({
  openUrl: vi.fn(),
}));

vi.mock("../../mermaid/requestMermaidSvg", () => ({
  requestMermaidSvg: requestMermaidSvgMock,
}));

vi.mock("../../utils/graphviz", () => ({
  loadGraphviz: loadGraphvizMock,
}));

vi.mock("@tauri-apps/plugin-opener", () => openerMock);

vi.mock("../../bindings", () => ({
  commands: {
    loadWorktreeChanges: loadWorktreeChangesMock,
    listArtifactPresentations: vi
      .fn()
      .mockResolvedValue({ status: "ok", data: [] }),
  },
}));

// Pierre renders into a shadow root; CodeSnippet.test.tsx covers it. Here the
// snippet exposes its source and language so block structure stays testable.
vi.mock("./CodeSnippet", () => ({
  default: ({ language, source }: { language: string; source: string }) => (
    <div data-testid="code-snippet" data-language={language}>
      <code>{source}</code>
    </div>
  ),
}));

// Mock scrollIntoView
Element.prototype.scrollIntoView = vi.fn();

function expectNoLengthControls() {
  expect(
    screen.queryByRole("button", { name: /Show (full content|more|less)/ })
  ).toBeNull();
}

describe("MarkdownContent", () => {
  describe("call diagrams", () => {
    const base = "a".repeat(40);
    const target = "b".repeat(40);
    const call = (label: string, line: number) => ({ label, path: "src/calls.ts", line });
    const fence = (language: string, payload: unknown) =>
      "```" + language + "\n" + JSON.stringify(payload) + "\n```";

    it("renders a current call tree with relationship labels and expandable branches", () => {
      render(<MarkdownContent text={fence("calltree", {
        snapshot: "working-tree",
        direction: "incoming",
        root: {
          ...call("dispatch", 5),
          children: [{
            ...call("QueuePanel", 8),
            relationship: "render",
            certainty: "dynamic",
            children: [call("subscribe", 9)],
          }],
        },
        incomplete: "The listener is chosen at runtime.",
      })} />);

      expect(screen.getByText("Call tree")).toBeInTheDocument();
      expect(screen.getByText("incoming · Working tree at time of answer")).toBeInTheDocument();
      expect(screen.getByText("render")).toBeInTheDocument();
      expect(screen.getByText("dynamic")).toBeInTheDocument();
      expect(screen.getByRole("status")).toHaveTextContent("The listener is chosen at runtime.");
      const disclosures = screen.getAllByText("1 branch");
      expect(disclosures[0].closest("details")).toHaveAttribute("open");
      expect(disclosures[1].closest("details")).not.toHaveAttribute("open");
      fireEvent.click(disclosures[1]);
      expect(disclosures[1].closest("details")).toHaveAttribute("open");
    });

    it("groups call changes by enclosing function and opens each side's source on demand", () => {
      loadWorktreeChangesMock.mockClear();
      const navigate = vi.fn();
      render(
        <FileReferenceNavigationContext.Provider value={navigate}>
          <MarkdownContent projectPath="/repo" text={fence("calldiff", {
            base,
            target,
            rows: [{
              old: call("submitOrder", 1),
              new: call("submitOrder", 2),
              children: [{ old: call("oldCall", 2), new: call("newCall", 3) }],
            }],
          })} />
        </FileReferenceNavigationContext.Provider>
      );

      const group = screen.getByRole("region", { name: "submitOrder" });
      expect(group.querySelectorAll("[data-root]")).toHaveLength(2);
      expect(screen.getByText("oldCall").closest("[data-change]")).toHaveAttribute("data-change", "removed");
      expect(screen.getByText("newCall").closest("[data-change]")).toHaveAttribute("data-change", "added");
      expect(loadWorktreeChangesMock).not.toHaveBeenCalled();
      expect(navigate).not.toHaveBeenCalled();
      const oldCall = screen.getByRole("button", { name: "oldCall" });
      expect(oldCall).toHaveAttribute("title", "src/calls.ts:2");
      expect(screen.queryByText("src/calls.ts:2")).not.toBeInTheDocument();
      fireEvent.click(oldCall);
      expect(navigate).toHaveBeenLastCalledWith({
        root: "/repo", path: "src/calls.ts", line: 2, column: null, commit: base,
      });
      fireEvent.click(screen.getByRole("button", { name: "newCall" }));
      expect(navigate).toHaveBeenLastCalledWith({
        root: "/repo", path: "src/calls.ts", line: 3, column: null, commit: target,
      });
      expect(screen.queryByText("oldCall();")).not.toBeInTheDocument();
    });

    it("requires an enclosing function and never computes legacy call diffs", () => {
      loadWorktreeChangesMock.mockClear();
      const { rerender } = render(<MarkdownContent projectPath="/repo" text={fence("calldiff", {
        base, target, rows: [{ old: call("oldCall", 2), new: call("newCall", 3) }],
      })} />);
      expect(screen.getByRole("alert")).toHaveTextContent("Each enclosing function needs its call changes");
      rerender(<MarkdownContent projectPath="/repo" text={fence("calldiff", {
        base, target, functions: ["submitOrder"],
      })} />);
      expect(screen.getByRole("alert")).toHaveTextContent("A call diff needs enclosing functions");
      expect(loadWorktreeChangesMock).not.toHaveBeenCalled();
    });

    it("rejects evidence paths outside the checkout and incomplete fences", () => {
      const input = { snapshot: base, root: { ...call("root", 1), path: "../outside.ts" } };
      const text = fence("calltree", input);
      const { rerender } = render(<MarkdownContent text={text.slice(0, -3)} />);
      expect(screen.queryByText("Call tree")).not.toBeInTheDocument();
      rerender(<MarkdownContent text={text} />);
      expect(screen.getByRole("alert")).toHaveTextContent("Source paths must be relative to the checkout.");
    });
  });

  beforeEach(() => {
    useEntityPanelStore.getState().reset();
    openerMock.openUrl.mockReset();
    openerMock.openUrl.mockResolvedValue(undefined);
    requestMermaidSvgMock.mockReset();
    requestMermaidSvgMock.mockResolvedValue(
      '<svg viewBox="0 0 100 40" style="max-width: 50px;" onload="alert(1)"><text>A --&gt; B</text><script>alert("x")</script></svg>'
    );
    graphvizMock.dot.mockReset();
    graphvizMock.dot.mockReturnValue(
      '<svg viewBox="0 0 120 60"><title>a</title><title>b</title></svg>'
    );
    loadGraphvizMock.mockReset();
    loadGraphvizMock.mockResolvedValue(graphvizMock);
  });

  afterEach(() => {
    cleanup();
    useEntityPanelStore.getState().reset();
    document.documentElement.classList.remove("light");
  });

  describe("diagram blocks", () => {
    const call = (label: string, line: number) => ({
      label,
      path: "src/calls.ts",
      line,
    });
    const fence = (language: string, payload: unknown) =>
      "```" + language + "\n" + JSON.stringify(payload) + "\n```";
    it.each([
      ["mermaid", "graph TD\n  A --> B", "Mermaid"],
      ["dot", "digraph { a -> b }", "DOT"],
    ])(
      "puts a %s diagram in a resizable block with cinema mode",
      async (language, body, label) => {
        render(<MarkdownContent text={`\`\`\`${language}\n${body}\n\`\`\``} />);
        const frame = await screen.findByTitle(`${label} diagram`);
        const block = screen.getByRole("region", { name: `${label} diagram` });
        expect(block).toContainElement(frame);
        expect(
          screen.getByRole("separator", { name: `${label} diagram height` })
        ).toBeInTheDocument();
        // A chosen height fills the box; the SVG fits inside it.
        fireEvent.keyDown(
          screen.getByRole("separator", { name: `${label} diagram height` }),
          { key: "End" }
        );
        expect(frame).toHaveStyle({ flex: "1 1 0" });
        expect(frame.getAttribute("srcdoc")).toContain(
          "height: 100% !important"
        );
        fireEvent.click(
          screen.getByRole("button", {
            name: `Open ${label} diagram in cinema mode`,
          })
        );
        expect(
          screen.getByRole("dialog", { name: `${label} diagram, cinema mode` })
        ).toContainElement(frame);
        fireEvent.click(
          screen.getByRole("button", { name: "Close cinema mode" })
        );
        fireEvent.click(
          screen.getByRole("button", { name: `Reset ${label} diagram size` })
        );
      }
    );

    it("puts call trees and statecharts in resizable blocks with cinema mode", () => {
      render(
        <MarkdownContent
          text={`${fence("calltree", {
            snapshot: "working-tree",
            direction: "incoming",
            root: { ...call("dispatch", 5), children: [] },
          })}\n\n\`\`\`statechart\n${JSON.stringify({
            id: "delivery",
            initial: "Work",
            states: { Work: { on: { DONE: "Done" } }, Done: { type: "final" } },
          })}\n\`\`\``}
        />
      );
      for (const label of ["Call tree", "Statechart"]) {
        expect(
          screen.getByRole("region", { name: `${label} diagram` })
        ).toBeInTheDocument();
        expect(
          screen.getByRole("button", {
            name: `Open ${label} diagram in cinema mode`,
          })
        ).toBeInTheDocument();
      }
      // The call tree's own caption names it once.
      expect(screen.getAllByText("Call tree")).toHaveLength(1);
      // The statechart's own grip gives way to the block's.
      expect(
        screen.queryByRole("separator", { name: "Resize statechart" })
      ).toBeNull();
    });
  });

  describe("plain text rendering", () => {
    it("renders plain text in a paragraph", () => {
      render(<MarkdownContent text="Hello world" />);
      const paragraph = screen.getByText("Hello world");
      expect(paragraph.tagName).toBe("P");
    });

    it("wraps content in a container with data-testid", () => {
      render(<MarkdownContent text="test" />);
      expect(screen.getByTestId("markdown-content")).toBeInTheDocument();
    });
  });

  describe("inline formatting", () => {
    it("renders bold text with strong tag", () => {
      render(<MarkdownContent text="This is **bold** text" />);
      const strong = screen.getByText("bold");
      expect(strong.tagName).toBe("STRONG");
      expect(strong.className).toContain("font-semibold");
    });

    it("renders italic text with em tag", () => {
      render(<MarkdownContent text="This is *italic* text" />);
      const em = screen.getByText("italic");
      expect(em.tagName).toBe("EM");
    });

    it("renders inline emphasis as serif italic at full --fg (not copper)", () => {
      // Cursive role B: inline prose <em> is Newsreader serif italic at full
      // --fg. It must be visually distinct from a heading accent word (copper).
      render(<MarkdownContent text="This is *emphasised* text" />);
      const em = screen.getByText("emphasised");
      expect(em.tagName).toBe("EM");
      expect(em.className).toContain("font-serif");
      expect(em.className).toContain("italic");
      expect(em.className).toContain("text-[var(--color-fg)]");
      // Explicitly NOT the copper accent used for heading accent words.
      expect(em.className).not.toContain("var(--color-accent)");
    });

    it("renders inline code with code tag and mono font", () => {
      render(<MarkdownContent text="Use `console.log()` here" />);
      const code = screen.getByText("console.log()");
      expect(code.tagName).toBe("CODE");
      expect(code.className).toContain("font-mono");
      expect(code.className).toContain("text-[var(--inline-code-fg)]");
      expect(code.className).toContain("bg-[var(--inline-code-bg)]");
    });
  });

  describe("headings", () => {
    it("renders h1 headings", () => {
      render(<MarkdownContent text="# Main Title" />);
      const heading = screen.getByText("Main Title");
      expect(heading.tagName).toBe("H1");
      expect(heading.className).toContain("text-xl");
      expect(heading.className).toContain("font-bold");
    });

    it("renders h2 headings", () => {
      render(<MarkdownContent text="## Section Title" />);
      const heading = screen.getByText("Section Title");
      expect(heading.tagName).toBe("H2");
      expect(heading.className).toContain("font-semibold");
    });

    it("renders h3 headings", () => {
      render(<MarkdownContent text="### Subsection" />);
      const heading = screen.getByText("Subsection");
      expect(heading.tagName).toBe("H3");
    });

    it("renders h4 headings", () => {
      render(<MarkdownContent text="#### Detail" />);
      const heading = screen.getByText("Detail");
      expect(heading.tagName).toBe("H4");
      expect(heading.className).toContain("font-semibold");
    });
  });

  describe("lists", () => {
    it("renders unordered lists with disc style", () => {
      render(<MarkdownContent text={"- Item one\n- Item two\n- Item three"} />);
      expect(screen.getByText("Item one")).toBeInTheDocument();
      expect(screen.getByText("Item two")).toBeInTheDocument();
      expect(screen.getByText("Item three")).toBeInTheDocument();

      const list = screen.getByText("Item one").closest("ul");
      expect(list).not.toBeNull();
      expect(list!.className).toContain("list-disc");
    });

    it("renders ordered lists with decimal style", () => {
      render(<MarkdownContent text={"1. First\n2. Second\n3. Third"} />);
      expect(screen.getByText("First")).toBeInTheDocument();
      const list = screen.getByText("First").closest("ol");
      expect(list).not.toBeNull();
      expect(list!.className).toContain("list-decimal");
    });
  });

  describe("links", () => {
    it.each(["task", "epic", "ticket", "workflow", "step", "artifact"])(
      "copies the full %s target independently of Markdown label formatting",
      async (type) => {
        const id = "860cde1b-9093-42ff-a19d-7453f3b7891b";
        const user = userEvent.setup();
        const writeText = vi
          .spyOn(navigator.clipboard, "writeText")
          .mockResolvedValue();
        const { rerender } = render(<span />);
        for (const label of [
          "A descriptive title",
          id.slice(0, 8),
          `\`${id.slice(0, 8)}\``,
        ]) {
          rerender(
            <VtbEntityCopyProvider>
              <MarkdownContent text={`[${label}](vtb://${type}/${id})`} />
            </VtbEntityCopyProvider>
          );
          await user.click(screen.getByRole("button"));
          expect(writeText).toHaveBeenLastCalledWith(id);
          expect(useEntityPanelStore.getState().selection).toBeNull();
          expect(screen.getByRole("link")).toHaveTextContent(
            label.replace(/`/g, "")
          );
        }
        expect(writeText).toHaveBeenCalledTimes(3);
      }
    );

    it("does not add entity copy controls to external links, prose, code, or project references", async () => {
      render(
        <VtbEntityCopyProvider>
          <MarkdownContent
            text={
              "[Docs](https://example.com) and `860cde1b` and 860cde1b\n\n```text\n[Ticket](vtb://ticket/full-id)\n```\n\n[Project](vtb://project/project-id)"
            }
          />
        </VtbEntityCopyProvider>
      );
      expect(screen.queryByRole("button")).not.toBeInTheDocument();
      expect(screen.getByTestId("external-url-link")).toHaveAttribute(
        "href",
        "https://example.com"
      );
      expect(await screen.findByTestId("code-snippet")).toHaveTextContent(
        "[Ticket](vtb://ticket/full-id)"
      );
    });

    it("renders typed Vertebrae entity links as actionable links", () => {
      render(
        <MarkdownContent text="Open [ticket](vtb://ticket/03111754-4769-47c1-a64c-078d73554af8)" />
      );
      const link = screen.getByTestId("vtb-entity-link");
      expect(link).toHaveAttribute("data-vtb-entity-type", "ticket");
      expect(link).toHaveAttribute(
        "data-vtb-entity-id",
        "03111754-4769-47c1-a64c-078d73554af8"
      );
      expect(link).toHaveAttribute(
        "data-vtb-route",
        "/tasks?taskId=03111754-4769-47c1-a64c-078d73554af8"
      );
    });

    it("opens a task panel when a rendered entity link is clicked", async () => {
      const user = userEvent.setup();
      const taskId = "03111754-4769-47c1-a64c-078d73554af8";
      render(<MarkdownContent text={`Open [task](vtb://task/${taskId})`} />);

      await user.click(screen.getByTestId("vtb-entity-link"));

      expect(useEntityPanelStore.getState().selection).toEqual({
        type: "task",
        taskId,
        target: { kind: "selected" },
      });
    });

    it("preserves the artifact fallback URL and keeps escaped labels literal", () => {
      const artifactId = "9b7c1a52-1f0e-4f43-a0c7-2b8d7e6b1c10";
      const taskId = "3f1d9f6e-5c1b-4f8e-9f55-0b6f0c7d2a11";
      render(
        <MarkdownContent
          text={`Artifact [report](vtb://artifact/${artifactId}) has been added to task [Ship \\[it\\] \\*now\\*](vtb://task/${taskId}).`}
        />
      );

      const [artifact, task] = screen.getAllByTestId("vtb-entity-link");
      expect(artifact).toHaveAttribute("data-vtb-entity-type", "artifact");
      expect(artifact).toHaveAttribute(
        "data-vtb-route",
        `/artifacts?artifactId=${artifactId}`
      );
      expect(artifact).toHaveTextContent("report");
      expect(task).toHaveAttribute("data-vtb-entity-type", "task");
      expect(task).toHaveTextContent("Ship [it] *now*");
    });

    it("colors ordinary links with the link token and keeps nested code on the inline tokens", () => {
      render(
        <MarkdownContent text="See [docs](https://example.com) and [`useStore`](https://example.com/api)." />
      );
      const [plain, codeLink] = screen.getAllByTestId("external-url-link");
      for (const link of [plain, codeLink]) {
        expect(link.className).toContain("text-[var(--link-fg)]");
        expect(link.className).not.toMatch(/(^|\s)text-accent(\s|$)/);
      }
      const code = screen.getByText("useStore");
      expect(code.tagName).toBe("CODE");
      expect(code.closest("a")).toBe(codeLink);
      expect(code.className).toContain("text-[var(--inline-code-fg)]");
      expect(code.className).toContain("bg-[var(--inline-code-bg)]");
    });

    it("keeps code inside entity links on the inline tokens", () => {
      render(
        <MarkdownContent text="Open [`fdf310ee`](vtb://ticket/fdf310ee-2189-4ca5-adeb-26b93bc918c2)" />
      );
      const link = screen.getByTestId("vtb-entity-link");
      expect(link.className).toContain("text-[var(--link-fg)]");
      const code = screen.getByText("fdf310ee");
      expect(code.tagName).toBe("CODE");
      expect(code.className).toContain("text-[var(--inline-code-fg)]");
      expect(code.className).toContain("bg-[var(--inline-code-bg)]");
    });

    it("styles local file references with the inline code tokens", () => {
      render(
        <MarkdownContent projectPath="/repo" text="See `src/main.rs:12`." />
      );
      const link = screen.getByTestId("local-file-reference-link");
      expect(link.className).toContain("text-[var(--inline-code-fg)]");
      expect(link.className).toContain("bg-[var(--inline-code-bg)]");
      expect(link.className).not.toContain("accent)");
    });

    it("renders unsupported Vertebrae link types as inert text", () => {
      render(<MarkdownContent text="See [run](vtb://taskrun/abc)." />);
      expect(screen.queryByTestId("vtb-entity-link")).toBeNull();
      expect(screen.getByTestId("vtb-entity-link-fallback")).toHaveTextContent(
        "run"
      );
    });

    it("renders valid inline file references and leaves traversal paths inert", () => {
      render(
        <MarkdownContent
          projectPath="/repo"
          text="See `src/main.rs:12:4` or `../private.rs`."
        />
      );
      const link = screen.getByTestId("local-file-reference-link");
      expect(link).toHaveAttribute("data-file-path", "src/main.rs");
      expect(link).toHaveAttribute("data-file-line", "12");
      expect(link).toHaveAttribute("data-file-column", "4");
      expect(screen.getByText("../private.rs").tagName).toBe("CODE");
    });

    it("renders ranged inline file references as actionable links", () => {
      render(
        <MarkdownContent
          projectPath="/repo"
          text="See `src/main.rs:8-12` and `src/lib.rs:L20-24`."
        />
      );

      const links = screen.getAllByTestId("local-file-reference-link");
      expect(links).toHaveLength(2);
      expect(links[0]).toHaveAttribute("data-file-path", "src/main.rs");
      expect(links[0]).toHaveAttribute("data-file-line", "8");
      expect(links[1]).toHaveAttribute("data-file-path", "src/lib.rs");
      expect(links[1]).toHaveAttribute("data-file-line", "20");
    });

    it.each([
      ["HTTPS", "https://example.com/path?q=value"],
      ["HTTP", "http://example.com/path"],
    ])("renders absolute %s links for external opening", (label, href) => {
      render(<MarkdownContent text={`Visit [${label}](${href})`} />);
      const link = screen.getByText(label);
      expect(link.tagName).toBe("A");
      expect(link).toHaveAttribute("href", href);
      expect(link).toHaveAttribute("target", "_blank");
      expect(link).toHaveAttribute("rel", "noopener noreferrer");
      expect(link).toHaveAttribute("data-actionable-reference", "external-url");
    });

    it("opens an absolute website link through the operating system browser", async () => {
      const user = userEvent.setup();
      const href = "https://example.com/docs";
      render(<MarkdownContent text={`Visit [documentation](${href})`} />);

      await user.click(screen.getByTestId("external-url-link"));

      expect(openerMock.openUrl).toHaveBeenCalledOnce();
      expect(openerMock.openUrl).toHaveBeenCalledWith(href);
    });

    it("uses the system browser for a modified primary website click", () => {
      const href = "https://example.com/docs";
      render(<MarkdownContent text={`Visit [documentation](${href})`} />);

      fireEvent.click(screen.getByTestId("external-url-link"), {
        button: 0,
        metaKey: true,
      });

      expect(openerMock.openUrl).toHaveBeenCalledWith(href);
    });

    it.each([
      ["relative", "/tasks/123"],
      ["file", "file:///tmp/private.txt"],
      ["mailto", "mailto:user@example.com"],
      ["tel", "tel:+123456789"],
      ["custom protocol", "vertebrae://task/123"],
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

  describe("blockquotes", () => {
    it("renders blockquotes with left border styling", () => {
      render(<MarkdownContent text="> This is a quote" />);
      const quote = screen.getByText("This is a quote").closest("blockquote");
      expect(quote).not.toBeNull();
      expect(quote!.className).toContain("border-l-2");
      expect(quote!.className).toContain("italic");
    });
  });

  describe("code blocks", () => {
    it("renders plain code far from the viewport and highlights it when near", async () => {
      const callbacks: IntersectionObserverCallback[] = [];
      vi.stubGlobal(
        "IntersectionObserver",
        class {
          constructor(callback: IntersectionObserverCallback) {
            callbacks.push(callback);
          }
          observe() {}
          unobserve() {}
          disconnect() {}
        }
      );
      vi.useFakeTimers();
      const rect = vi
        .spyOn(Element.prototype, "getBoundingClientRect")
        .mockReturnValue({ top: 50_000, bottom: 50_100 } as DOMRect);
      try {
        const { container } = render(
          <MarkdownContent text={"```ts\nconst far = true;\n```"} />
        );
        expect(screen.queryByTestId("code-snippet")).toBeNull();
        const plain = container.querySelector("code")!;
        expect(plain.textContent).toBe("const far = true;");

        const body = plain.parentElement!.parentElement!;
        act(() =>
          callbacks.forEach((callback) =>
            callback(
              [
                { target: body, isIntersecting: true },
              ] as unknown as IntersectionObserverEntry[],
              {} as IntersectionObserver
            )
          )
        );
        expect(screen.queryByTestId("code-snippet")).toBeNull();
        act(() => vi.advanceTimersByTime(NEAR_VIEWPORT_DWELL_MS));
        vi.useRealTimers();
        expect(await screen.findByTestId("code-snippet")).toHaveTextContent(
          "const far = true;"
        );
      } finally {
        rect.mockRestore();
        vi.useRealTimers();
        vi.unstubAllGlobals();
      }
    });

    it("renders very large code blocks in full without a length control", () => {
      const source = `\`\`\`typescript\n${"const value = 1;\n".repeat(800)}const tail = 2;\n\`\`\``;
      const { container } = render(<MarkdownContent text={source} />);

      expect(container.querySelector("code")?.textContent).toContain(
        "const tail = 2;"
      );
      expectNoLengthControls();
    });

    it("renders markdown beyond the former character threshold in full", () => {
      const tail = "FINAL-MARKDOWN-PARAGRAPH";
      const source = `# Heading\n\n${"**word** ".repeat(2_000)}\n\n${tail}`;
      render(<MarkdownContent text={source} />);

      expect(
        screen.getByRole("heading", { name: "Heading" })
      ).toBeInTheDocument();
      expect(screen.getByText(tail)).toBeInTheDocument();
      expectNoLengthControls();
    });

    it("renders plain text beyond the former line threshold in full", () => {
      const lines = Array.from({ length: 400 }, (_, i) => `plain line ${i}`);
      render(<MarkdownContent text={lines.join("\n\n")} />);

      expect(screen.getByText("plain line 0")).toBeInTheDocument();
      expect(screen.getByText("plain line 399")).toBeInTheDocument();
      expectNoLengthControls();
    });

    it("keeps complete content while streaming across the former thresholds", () => {
      let text = "";
      const { rerender } = render(<MarkdownContent text={text} />);
      for (let chunk = 0; chunk < 300; chunk++) {
        text += `streamed line ${chunk}\n\n`;
        rerender(<MarkdownContent text={text} />);
      }

      expect(screen.getByText("streamed line 0")).toBeInTheDocument();
      expect(screen.getByText("streamed line 299")).toBeInTheDocument();
      expectNoLengthControls();
    }, 15_000);

    it("renders syntax highlighting and actionable links for large markdown immediately", () => {
      const prefix = "preview line\n".repeat(250);
      const source = `${prefix}\n\`src/main.rs:42\`\n\n[docs](https://example.com/docs)\n\n\`\`\`rust\nfn recovered() {}\n\`\`\``;
      const { container } = render(
        <MarkdownContent projectPath="/repo" text={source} />
      );

      expect(screen.getByTestId("local-file-reference-link")).toHaveAttribute(
        "data-file-path",
        "src/main.rs"
      );
      expect(screen.getByTestId("local-file-reference-link")).toHaveAttribute(
        "data-file-line",
        "42"
      );
      expect(screen.getByTestId("external-url-link")).toHaveAttribute(
        "rel",
        "noopener noreferrer"
      );
      expect(container.querySelector("code")?.textContent).toContain(
        "fn recovered() {}"
      );
      expect(screen.getByText("rust")).toBeInTheDocument();
    });

    it("renders fenced code blocks with language label", () => {
      const markdown = "```typescript\nconst x = 42;\n```";
      const { container } = render(<MarkdownContent text={markdown} />);
      expect(screen.getByText("typescript")).toBeInTheDocument();
      // Syntax highlighter splits tokens across spans, so check the code element's text content
      const codeEl = container.querySelector("code");
      expect(codeEl).not.toBeNull();
      expect(codeEl!.textContent).toContain("const");
      expect(codeEl!.textContent).toContain("42");
    });

    it("renders fenced code blocks through the Pierre snippet", async () => {
      render(<MarkdownContent text={"```typescript\nconst x = 42;\n```"} />);

      const snippet = await screen.findByTestId("code-snippet");
      expect(snippet).toHaveAttribute("data-language", "typescript");
      expect(snippet.textContent).toBe("const x = 42;");
    });

    it("renders fenced code blocks without language and no language label", () => {
      const markdown = "```\nplain code\n```";
      const { container } = render(<MarkdownContent text={markdown} />);
      expect(screen.getByText("plain code")).toBeInTheDocument();
      // Should not render a language label bar
      const languageLabel = container.querySelector(
        ".font-mono.text-\\[11px\\]"
      );
      expect(languageLabel).toBeNull();
    });

    it("renders multi-line code blocks with exact content", () => {
      const markdown = "```js\nline1\nline2\nline3\n```";
      const { container } = render(<MarkdownContent text={markdown} />);
      expect(screen.getByText("js")).toBeInTheDocument();
      const codeEl = container.querySelector("code");
      expect(codeEl).not.toBeNull();
      // Trailing newline should be stripped, content should be exact
      expect(codeEl!.textContent).toBe("line1\nline2\nline3");
    });

    it("renders a completed Mermaid fence as a sandboxed diagram", async () => {
      const markdown = "```mermaid\ngraph TD\n  A --> B\n```";
      render(<MarkdownContent text={markdown} />);

      const frame = await screen.findByTitle("Mermaid diagram");
      expect(frame).toHaveAttribute("sandbox", "");
      expect(frame).toHaveAttribute("scrolling", "no");
      expect(frame).not.toHaveClass("h-72");
      expect(frame).toHaveStyle({ aspectRatio: "100 / 40" });
      expect(frame).toHaveStyle({ maxWidth: "50px" });
      expect(frame).not.toHaveStyle({ minHeight: "8rem" });
      expect(frame).toHaveAttribute("srcdoc", expect.stringContaining("<svg"));
      expect(frame).toHaveAttribute(
        "srcdoc",
        expect.not.stringContaining("<script>")
      );
      expect(frame).toHaveAttribute(
        "srcdoc",
        expect.not.stringContaining("onload")
      );
      expect(requestMermaidSvgMock).toHaveBeenCalledWith(
        "graph TD\n  A --> B",
        expect.stringMatching(/^diagram-/),
        expect.any(AbortSignal)
      );
      expect(screen.queryByTestId("diagram-fallback")).toBeNull();
    });

    it("keeps other markdown interactive while mermaid rendering is pending", async () => {
      let finishRender: (svg: string) => void = () => undefined;
      requestMermaidSvgMock.mockReturnValueOnce(
        new Promise<string>((resolve) => {
          finishRender = resolve;
        })
      );
      render(
        <>
          <MarkdownContent text={"```mermaid\ngraph TD\n  A --> B\n```"} />
          <MarkdownContent text="Another chat session remains interactive." />
        </>
      );

      await waitFor(() => {
        expect(requestMermaidSvgMock).toHaveBeenCalled();
      });
      expect(
        screen.getByText("Rendering Mermaid diagram...")
      ).toBeInTheDocument();
      expect(
        screen.getByText("Another chat session remains interactive.")
      ).toBeInTheDocument();

      finishRender('<svg viewBox="0 0 100 40"><text>A --&gt; B</text></svg>');

      expect(await screen.findByTitle("Mermaid diagram")).toBeInTheDocument();
    });

    it("aborts mermaid rendering when the diagram is unmounted", async () => {
      requestMermaidSvgMock.mockReturnValueOnce(new Promise(() => undefined));
      const { unmount } = render(
        <MarkdownContent text={"```mermaid\ngraph TD\n  A --> B\n```"} />
      );

      await waitFor(() => {
        expect(requestMermaidSvgMock).toHaveBeenCalled();
      });
      const signal = requestMermaidSvgMock.mock.calls[0][2] as AbortSignal;

      unmount();

      expect(signal.aborted).toBe(true);
    });

    it("renders a large diagram from its full source immediately", async () => {
      const diagram = `graph TD\n${"  A --> B\n".repeat(250)}  TAIL --> END`;
      render(<MarkdownContent text={`\`\`\`mermaid\n${diagram}\n\`\`\``} />);

      expect(await screen.findByTitle("Mermaid diagram")).toBeInTheDocument();
      expect(requestMermaidSvgMock).toHaveBeenCalledWith(
        diagram,
        expect.stringMatching(/^diagram-/),
        expect.any(AbortSignal)
      );
    });

    it("falls back to highlighted source with an error for invalid Mermaid", async () => {
      requestMermaidSvgMock.mockRejectedValueOnce(new Error("Parse error"));
      const markdown = "```mermaid\ngraph TD\n  A -- B\n```";
      const { container } = render(<MarkdownContent text={markdown} />);

      expect(
        await screen.findByText("Unable to render Mermaid diagram: Parse error")
      ).toBeInTheDocument();
      expect(screen.queryByTitle("Mermaid diagram")).toBeNull();
      expect(screen.getByTestId("diagram-fallback")).toBeInTheDocument();
      const codeEl = container.querySelector("code");
      expect(codeEl).not.toBeNull();
      expect(codeEl!.textContent).toBe("graph TD\n  A -- B");
    });

    it("safely falls back with the complete source for a malformed large diagram", async () => {
      requestMermaidSvgMock.mockRejectedValueOnce(
        new Error("Large parse error")
      );
      const diagram = `graph TD\n${"  A -- B\n".repeat(250)}  BROKEN TAIL`;
      const { container } = render(
        <MarkdownContent text={`\`\`\`mermaid\n${diagram}\n\`\`\``} />
      );

      expect(
        await screen.findByText(
          "Unable to render Mermaid diagram: Large parse error"
        )
      ).toBeInTheDocument();
      expect(screen.getByTestId("diagram-fallback")).toBeInTheDocument();
      expect(container.querySelector("code")?.textContent).toBe(diagram);
    });

    it("falls back with the original source when Graphviz rejects malformed DOT", async () => {
      const source = "digraph { a -> }";
      graphvizMock.dot.mockImplementationOnce(() => {
        throw new Error("syntax error");
      });

      const { container } = render(
        <MarkdownContent text={`\`\`\`dot\n${source}\n\`\`\``} />
      );

      expect(
        await screen.findByText("Unable to render DOT diagram: syntax error")
      ).toBeInTheDocument();
      expect(screen.queryByTitle("DOT diagram")).toBeNull();
      expect(screen.getByTestId("diagram-fallback")).toBeInTheDocument();
      expect(container.querySelector("code")?.textContent).toBe(source);
      expect(graphvizMock.dot).toHaveBeenCalledWith(source);
    });

    it("falls back with the original source when Graphviz fails to load", async () => {
      const source = "digraph { a -> b; }";
      loadGraphvizMock.mockRejectedValueOnce(new Error("WASM load error"));

      const { container } = render(
        <MarkdownContent text={`\`\`\`dot\n${source}\n\`\`\``} />
      );

      expect(
        await screen.findByText("Unable to render DOT diagram: WASM load error")
      ).toBeInTheDocument();
      expect(screen.queryByTitle("DOT diagram")).toBeNull();
      expect(screen.getByTestId("diagram-fallback")).toBeInTheDocument();
      expect(container.querySelector("code")?.textContent).toBe(source);
      expect(graphvizMock.dot).not.toHaveBeenCalled();
    });

    it("renders large DOT content immediately", async () => {
      const source = `digraph {\n${"  a -> b;\n".repeat(250)}}`;
      render(<MarkdownContent text={`\`\`\`dot\n${source}\n\`\`\``} />);

      expect(await screen.findByTitle("DOT diagram")).toBeInTheDocument();
      expect(graphvizMock.dot).toHaveBeenCalledWith(source);
    });

    it.each(["dot", "graphviz"])(
      "renders a completed %s fence as a sandboxed DOT diagram",
      async (language) => {
        const source = "digraph { a -> b; }";
        render(
          <MarkdownContent text={`\`\`\`${language}\n${source}\n\`\`\``} />
        );

        const frame = await screen.findByTitle("DOT diagram");
        expect(frame).toHaveAttribute("sandbox", "");
        expect(frame).toHaveAttribute(
          "srcdoc",
          expect.stringContaining("<svg")
        );
        expect(frame).toHaveAttribute(
          "srcdoc",
          expect.stringContaining("<title>a</title>")
        );
        expect(graphvizMock.dot).toHaveBeenCalledWith(source);
        expect(screen.queryByTestId("diagram-fallback")).toBeNull();
      }
    );

    it("sanitizes untrusted Graphviz SVG before embedding it in the sandbox", async () => {
      graphvizMock.dot.mockReturnValueOnce(`
        <svg xmlns:xlink="http://www.w3.org/1999/xlink" width="240pt" height="120pt" viewBox="0 0 240 120" onload="alert(1)">
          <defs><path id="safe-shape" d="M0 0h10v10z" /></defs>
          <use href="#safe-shape" />
          <a href="https://attacker.example/" xlink:href="javascript:alert(2)" onclick="alert(3)"><text>link</text></a>
          <image href="https://attacker.example/image.svg" src="data:text/html,%3Cscript%3Ealert(4)%3C/script%3E" />
          <path d="M0 0h10" onmouseover="alert(5)" style="fill: url(https://attacker.example/fill.svg)" />
          <script>alert(6)</script>
          <foreignObject><div>unsafe HTML</div></foreignObject>
        </svg>
      `);

      render(
        <MarkdownContent text={`\`\`\`dot\ndigraph { a -> b; }\n\`\`\``} />
      );

      const frame = await screen.findByTitle("DOT diagram");
      const srcDoc = frame.getAttribute("srcdoc");

      expect(srcDoc).not.toBeNull();
      expect(srcDoc).toContain('href="#safe-shape"');
      expect(srcDoc).not.toContain("attacker.example");
      expect(srcDoc).not.toContain("javascript:");
      expect(srcDoc).not.toContain("data:text/html");
      expect(srcDoc).not.toMatch(/on(?:load|click|mouseover)=/i);
      expect(srcDoc).not.toMatch(/<script\b/i);
      expect(srcDoc).not.toMatch(/<foreignobject\b/i);
      expect(srcDoc).toContain("default-src 'none'");
      expect(frame).toHaveAttribute("sandbox", "");
    });

    it("uses Graphviz viewBox dimensions for responsive sizing", async () => {
      graphvizMock.dot.mockReturnValueOnce(
        '<svg width="100000pt" height="50000pt" viewBox="-12.5 4 240 120"><title>large graph</title></svg>'
      );

      render(
        <MarkdownContent text={`\`\`\`graphviz\ndigraph { a -> b; }\n\`\`\``} />
      );

      const frame = await screen.findByTitle("DOT diagram");

      expect(frame).toHaveClass("w-full");
      expect(frame).toHaveStyle({ aspectRatio: "240 / 120" });
      expect(frame).not.toHaveStyle({ maxWidth: "100000px" });
    });

    it("falls back to positive SVG dimensions when viewBox is unusable", async () => {
      graphvizMock.dot.mockReturnValueOnce(
        '<svg width="180pt" height="90pt" viewBox="0 0 0 0"><title>dimensioned graph</title></svg>'
      );

      render(
        <MarkdownContent text={`\`\`\`dot\ndigraph { a -> b; }\n\`\`\``} />
      );

      const frame = await screen.findByTitle("DOT diagram");

      expect(frame).toHaveStyle({ aspectRatio: "180 / 90" });
      expect(frame).toHaveStyle({ maxWidth: "180px" });
    });
  });

  describe("tables (GFM)", () => {
    it("renders GFM tables with proper structure", () => {
      const markdown =
        "| Name | Value |\n| --- | --- |\n| Alpha | 1 |\n| Beta | 2 |";
      render(<MarkdownContent text={markdown} />);

      expect(screen.getByText("Name")).toBeInTheDocument();
      expect(screen.getByText("Value")).toBeInTheDocument();
      expect(screen.getByText("Alpha")).toBeInTheDocument();
      expect(screen.getByText("1")).toBeInTheDocument();
      expect(screen.getByText("Beta")).toBeInTheDocument();
      expect(screen.getByText("2")).toBeInTheDocument();

      const nameHeader = screen.getByText("Name");
      expect(nameHeader.tagName).toBe("TH");
      expect(nameHeader.className).toContain("font-medium");

      const alphaCell = screen.getByText("Alpha");
      expect(alphaCell.tagName).toBe("TD");
    });
  });

  describe("horizontal rules", () => {
    it("renders horizontal rules", () => {
      const { container } = render(
        <MarkdownContent text={"Above\n\n---\n\nBelow"} />
      );
      const hr = container.querySelector("hr");
      expect(hr).not.toBeNull();
      expect(hr!.className).toContain("border-border");
    });
  });

  describe("streaming / partial markdown", () => {
    it("renders unclosed code fence without breaking", () => {
      const partial = "Here is code:\n```python\ndef hello():";
      const { container } = render(<MarkdownContent text={partial} />);
      expect(
        container.querySelector('[data-testid="markdown-content"]')
      ).toBeInTheDocument();
      // Syntax highlighter splits tokens, so check via code element text content
      const codeEl = container.querySelector("code");
      expect(codeEl).not.toBeNull();
      expect(codeEl!.textContent).toContain("def");
      expect(codeEl!.textContent).toContain("hello");
    });

    it("does not render or report errors for unclosed Mermaid fences", async () => {
      const partial = "Here is a diagram:\n```mermaid\ngraph TD\n  A -->";
      const { container } = render(<MarkdownContent text={partial} />);

      expect(
        container.querySelector('[data-testid="markdown-content"]')
      ).toBeInTheDocument();
      await waitFor(() => {
        expect(requestMermaidSvgMock).not.toHaveBeenCalled();
      });
      expect(screen.queryByTitle("Mermaid diagram")).toBeNull();
      expect(screen.queryByTestId("diagram-fallback")).toBeNull();
      const codeEl = container.querySelector("code");
      expect(codeEl).not.toBeNull();
      expect(codeEl!.textContent).toContain("graph TD");
      expect(codeEl!.textContent).toContain("A -->");
    });

    it("does not render or report errors for an unclosed DOT fence", async () => {
      const partial = "Here is a diagram:\n```dot\ndigraph { a ->";
      const { container } = render(<MarkdownContent text={partial} />);

      expect(
        container.querySelector('[data-testid="markdown-content"]')
      ).toBeInTheDocument();
      await waitFor(() => {
        expect(loadGraphvizMock).not.toHaveBeenCalled();
      });
      expect(screen.queryByTitle("DOT diagram")).toBeNull();
      expect(screen.queryByTestId("diagram-fallback")).toBeNull();
      const codeEl = container.querySelector("code");
      expect(codeEl).not.toBeNull();
      expect(codeEl!.textContent).toContain("digraph { a ->");
    });

    it("renders partial bold syntax without breaking", () => {
      const partial = "This is **bold but not clo";
      const { container } = render(<MarkdownContent text={partial} />);
      expect(
        container.querySelector('[data-testid="markdown-content"]')
      ).toBeInTheDocument();
    });

    it("renders partial list without breaking", () => {
      const partial = "Items:\n- First\n- Second\n- ";
      const { container } = render(<MarkdownContent text={partial} />);
      expect(
        container.querySelector('[data-testid="markdown-content"]')
      ).toBeInTheDocument();
      expect(screen.getByText("First")).toBeInTheDocument();
      expect(screen.getByText("Second")).toBeInTheDocument();
    });

    it("renders empty text without breaking", () => {
      const { container } = render(<MarkdownContent text="" />);
      expect(
        container.querySelector('[data-testid="markdown-content"]')
      ).toBeInTheDocument();
    });
  });

  describe("complex markdown", () => {
    it("renders a mix of headings, lists, code, and text", () => {
      const markdown = [
        "## Overview",
        "",
        "This function does the following:",
        "",
        "1. Reads the file",
        "2. Parses the content",
        "3. Returns the result",
        "",
        "Example:",
        "",
        "```rust",
        "fn main() {",
        '    println!("hello");',
        "}",
        "```",
        "",
        "Use `main()` to start.",
      ].join("\n");

      render(<MarkdownContent text={markdown} />);

      expect(screen.getByText("Overview")).toBeInTheDocument();
      expect(screen.getByText("Overview").tagName).toBe("H2");
      expect(screen.getByText("Reads the file")).toBeInTheDocument();
      expect(screen.getByText("rust")).toBeInTheDocument();
      expect(screen.getByText("main()")).toBeInTheDocument();
      expect(screen.getByText("main()").tagName).toBe("CODE");
    });

    it("renders GFM strikethrough text", () => {
      render(<MarkdownContent text="This is ~~deleted~~ text" />);
      const deleted = screen.getByText("deleted");
      expect(deleted.tagName).toBe("DEL");
    });

    it("renders GFM task lists", () => {
      const markdown = "- [x] Done\n- [ ] Not done";
      render(<MarkdownContent text={markdown} />);
      expect(screen.getByText("Done")).toBeInTheDocument();
      expect(screen.getByText("Not done")).toBeInTheDocument();
    });
  });

  describe("inline JSON pretty-printing", () => {
    function jsonCodeText(): string {
      const container = screen.getByTestId("markdown-content");
      // Syntax highlighter splits tokens across spans; flatten to text.
      const code = container.querySelector("code");
      return code?.textContent ?? "";
    }

    it("hoists inline JSON in prose into a pretty-printed code block", () => {
      const message =
        'Here is the result: {"key":"value","nested":{"a":1,"b":2}} done.';
      render(<MarkdownContent text={message} />);
      const rendered = jsonCodeText();
      expect(rendered).toContain('"key": "value"');
      expect(rendered).toContain('"nested": {');
      // Multi-line indication: more than one newline post-format.
      expect(rendered.split("\n").length).toBeGreaterThan(2);
    });

    it("hoists inline JSON arrays from prose", () => {
      const message = 'Got [{"id":1,"v":"a"},{"id":2,"v":"b"}] back.';
      render(<MarkdownContent text={message} />);
      const rendered = jsonCodeText();
      expect(rendered).toContain('"id": 1');
      expect(rendered).toContain('"v": "a"');
    });

    it("leaves prose untouched when no JSON is present", () => {
      render(<MarkdownContent text="No json here, just words {and braces}." />);
      // `{and braces}` is not valid JSON; should not become a code block.
      expect(
        screen.getByTestId("markdown-content").querySelector("pre")
      ).toBeNull();
    });

    it("skips JSON inside existing fenced code blocks", () => {
      const message = '```json\n{"already":"fenced"}\n```\nFollow-up text.';
      render(<MarkdownContent text={message} />);
      // Only one code block — the existing fence — not double-wrapped.
      const preBlocks = screen
        .getByTestId("markdown-content")
        .querySelectorAll("pre");
      expect(preBlocks.length).toBe(1);
    });

    it("skips JSON inside inline code spans", () => {
      const message = 'Use `{"raw":"json"}` literally.';
      render(<MarkdownContent text={message} />);
      // No code BLOCK (pre) — only the inline code span.
      const preBlocks = screen
        .getByTestId("markdown-content")
        .querySelectorAll("pre");
      expect(preBlocks.length).toBe(0);
    });

    it("does not wrap empty objects or arrays", () => {
      render(<MarkdownContent text="Got back {} or []." />);
      const preBlocks = screen
        .getByTestId("markdown-content")
        .querySelectorAll("pre");
      expect(preBlocks.length).toBe(0);
    });

    it("ignores brace-like prose that isn't valid JSON", () => {
      render(
        <MarkdownContent text='Template like {name: "foo", id: bar} is not JSON.' />
      );
      const preBlocks = screen
        .getByTestId("markdown-content")
        .querySelectorAll("pre");
      expect(preBlocks.length).toBe(0);
    });

    it("handles JSON containing strings with braces correctly", () => {
      const message =
        'Result: {"label":"contains {nested} text","ok":true} after.';
      render(<MarkdownContent text={message} />);
      const rendered = jsonCodeText();
      expect(rendered).toContain('"label": "contains {nested} text"');
      expect(rendered).toContain('"ok": true');
    });

    it("hoists multiple inline JSON blocks in the same message", () => {
      const message =
        'First {"a":1,"b":2} and second [{"x":10},{"x":20}] done.';
      render(<MarkdownContent text={message} />);
      const preBlocks = screen
        .getByTestId("markdown-content")
        .querySelectorAll("pre");
      expect(preBlocks.length).toBe(2);
    });

    it("pretty-prints Elixir map syntax in a json fence", () => {
      // Sacrum (Elixir) often emits maps with `=>` separators when an
      // agent quotes a payload back at the user.
      const message =
        '```json\n%{"additionalProperties" => false, "properties" => %{"failed" => %{"items" => %{"type" => "string"}}}}\n```';
      render(<MarkdownContent text={message} />);
      const rendered = jsonCodeText();
      expect(rendered).toContain('"additionalProperties": false');
      expect(rendered).toContain('"properties": {');
      expect(rendered).toContain('"items": {');
      // Multi-line: at least one nested key on its own indented line.
      expect(rendered.split("\n").length).toBeGreaterThan(4);
    });

    it("pretty-prints Elixir maps that use the unicode ⇒ separator", () => {
      const message = '```json\n%{"a" ⇒ 1, "b" ⇒ %{"c" ⇒ 2}}\n```';
      render(<MarkdownContent text={message} />);
      const rendered = jsonCodeText();
      expect(rendered).toContain('"a": 1');
      expect(rendered).toContain('"b": {');
      expect(rendered).toContain('"c": 2');
    });

    it("hoists bare Elixir maps just like bare JSON", () => {
      // No fence: maybeWrapBareJson should pick up `%{...}` content.
      const message = '%{"id" => "abc-123", "ok" => true, "n" => 42}';
      render(<MarkdownContent text={message} />);
      const rendered = jsonCodeText();
      expect(rendered).toContain('"id": "abc-123"');
      expect(rendered).toContain('"ok": true');
      expect(rendered).toContain('"n": 42');
    });

    it("does not mangle JSON strings that contain => or ⇒", () => {
      // String value contains `=>` — must NOT be replaced with `:`.
      const message = '```json\n{"comment": "a => b", "ok": true}\n```';
      render(<MarkdownContent text={message} />);
      const rendered = jsonCodeText();
      expect(rendered).toContain('"comment": "a => b"');
      expect(rendered).toContain('"ok": true');
    });

    it("leaves Elixir maps with atom keys untouched", () => {
      // `%{status: :ok}` uses atom shorthand which we don't translate;
      // JSON.parse fails on the conversion so the source is preserved.
      const message = "```json\n%{status: :ok, count: 3}\n```";
      const { container } = render(<MarkdownContent text={message} />);
      const code = container.querySelector("code");
      expect(code?.textContent).toContain("%{status: :ok, count: 3}");
    });
  });
});
