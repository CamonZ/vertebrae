import { beforeAll, describe, expect, it, vi } from "vitest";
import { render, screen, waitFor } from "@testing-library/react";
import { MarkdownContent } from "./MarkdownContent";
import mathCss from "./markdownMath.css?raw";

const requestMermaidSvgMock = vi.hoisted(() => vi.fn());
vi.mock("../../mermaid/requestMermaidSvg", () => ({
  requestMermaidSvg: requestMermaidSvgMock,
}));
vi.mock("./CodeSnippet", () => ({
  default: ({ source }: { source: string }) => (
    <code data-testid="code-snippet">{source}</code>
  ),
}));

const show = (text: string) =>
  render(<MarkdownContent text={text} />).container;
const formulas = (root: ParentNode) =>
  [...root.querySelectorAll('[role="math"]')].map((el) => ({
    tex: el.getAttribute("aria-label"),
    display: el.querySelector(".katex-display") !== null,
  }));
const inline = (tex: string) => ({ tex, display: false });
const display = (tex: string) => ({ tex, display: true });

describe("chat math", () => {
  // Once the on-demand renderer has loaded, later formulas render at once.
  beforeAll(async () => {
    const { unmount } = render(<MarkdownContent text="$x$" />);
    await screen.findByRole("math");
    unmount();
  });

  it.each([
    ["\\(x^2\\)", inline("x^2")],
    ["$x^2$", inline("x^2")],
    ["\\[y=f_\\theta(x)\\]", display("y=f_\\theta(x)")],
    ["$$y=f_\\theta(x)$$", display("y=f_\\theta(x)")],
    ["\\[\ny=f_\\theta(x)\n\\]", display("y=f_\\theta(x)")],
    ["$$\ny=f_\\theta(x)\n$$", display("y=f_\\theta(x)")],
  ])("typesets %j alone and between prose", (source, formula) => {
    expect(formulas(show(source))).toEqual([formula]);
    const root = show(`Before ${source} after.`);
    expect(formulas(root)).toEqual([formula]);
    expect(root).toHaveTextContent(/^Before .* after\.$/);
    expect(root.textContent).not.toMatch(/[\\$]/);
  });

  it.each([
    ["\\[\na\n- b\n+ c\n= d\n\\]", "a\n- b\n+ c\n= d"],
    ["\\[\r\na\r\n+ b\r\n\\]", "a\r\n+ b"],
    ["\\[ x \\in [1, 2, 3, 4, 5] \\]", "x \\in [1, 2, 3, 4, 5]"],
    [
      "\\[\n\\begin{aligned}\na &= b \\\\[2pt]\nc &= d\n\\end{aligned}\n\\]",
      "\\begin{aligned}\na &= b \\\\[2pt]\nc &= d\n\\end{aligned}",
    ],
    ["$$a_*b_* + \\text{if $z$}$$", "a_*b_* + \\text{if $z$}"],
  ])("hands %j to KaTeX before Markdown reads it", (source, tex) => {
    const root = show(source);
    expect(formulas(root)).toEqual([display(tex)]);
    expect(root.querySelector("ul, h1, em, pre")).toBeNull();
  });

  it("typesets inside lists, quotes, tables, headings and links", () => {
    const root = show(
      [
        "## Loss \\(L\\)",
        "- first\n  \\[\n  a\n  + b\n  \\]\n- second $c$",
        "> quoted\n> \\[\n> d\n> \\]\n> end",
        "| p | q |\n|---|---|\n| $e$ | \\(f\\) |",
        "[see $g$](https://example.com/a)",
        "1. step\n\\[\nh\n\\]\n\nafter",
      ].join("\n\n")
    );
    expect(formulas(must(root.querySelector("h2")))).toEqual([inline("L")]);
    const items = root.querySelectorAll("ul > li");
    expect(items).toHaveLength(2);
    expect(formulas(must(items[0]))[0]?.tex?.replace(/\s+/g, " ")).toBe(
      "a + b"
    );
    expect(formulas(must(items[1]))).toEqual([inline("c")]);
    const quote = must(root.querySelector("blockquote"));
    expect(formulas(quote)).toEqual([display("d")]);
    expect(quote).toHaveTextContent(/^quoted.*end$/s);
    expect(formulas(must(root.querySelector("table")))).toEqual([
      inline("e"),
      inline("f"),
    ]);
    expect(formulas(screen.getByRole("link"))).toEqual([inline("g")]);
    expect(formulas(root).at(-1)).toEqual(display("h"));
    expect(screen.getByText("after").tagName).toBe("P");
  });

  it.each([
    ["\\(x^2\\)", "x^2"],
    ["$x^2$", "x^2"],
    ["\\[\ny=x\n\\]", "y=x"],
    ["$$\ny=x\n$$", "y=x"],
  ])(
    "typesets %j only once it is complete, whatever the chunking",
    (source, tex) => {
      const view = render(<MarkdownContent text="Before " />);
      for (let size = 1; size <= source.length; size++) {
        view.rerender(
          <MarkdownContent text={`Before\n\n${source.slice(0, size)}`} />
        );
        expect(formulas(view.container).map((f) => f.tex)).toEqual(
          size === source.length ? [tex] : []
        );
        expect(screen.getByText("Before").tagName).toBe("P");
      }
      view.rerender(<MarkdownContent text={`Before\n\n${source}\n\nAfter`} />);
      expect(formulas(view.container).map((f) => f.tex)).toEqual([tex]);
      expect(screen.getByText("After").tagName).toBe("P");
    }
  );

  it.each(["\\[\ny = x", "$$\ny = x", "\\(y = x", "$y = x"])(
    "keeps the blocks after unfinished %j",
    (unfinished) => {
      const root = show(
        `Intro\n\n${unfinished}\n\n- item **bold**\n\n\`\`\`\ncode\n\`\`\`\n\nThen \\(z\\).`
      );
      expect(formulas(root)).toEqual([inline("z")]);
      expect(root).toHaveTextContent("y = x");
      expect(screen.getByText("bold").closest("li")).toHaveTextContent(
        "item bold"
      );
      expect(root.querySelector("pre")).toHaveTextContent("code");
    }
  );

  it.each([
    "\\(\\frac{a}{\\)",
    "\\[\n\\nosuchcommand{x}\n\\]",
    "$\\left( x$",
    "\\(\\href{javascript:alert(1)}{x}\\)",
    "\\(\\htmlStyle{position:fixed}{x}\\)",
    "\\(\\includegraphics{https://example.com/a.png}\\)",
  ])(
    "shows the source of math KaTeX cannot or must not typeset: %j",
    (source) => {
      const root = show(`Before ${source} **after**`);
      expect(formulas(root)).toEqual([]);
      expect(root.textContent).toBe(`Before ${source} after`);
      expect(root.querySelector("a, img, [style]")).toBeNull();
      expect(screen.getByText("after").tagName).toBe("STRONG");
    }
  );

  it.each([
    ["It costs $10 and $20.", "It costs $10 and $20."],
    ["$10-$20, $5/$6 or 7$", "$10-$20, $5/$6 or 7$"],
    ["Between $10 or 20$ total", "Between $10 or 20$ total"],
    ["US$10 and A$", "US$10 and A$"],
    ["Set $HOME/$USER and $FOO:$BAR", "Set $HOME/$USER and $FOO:$BAR"],
    ["\\$x\\$ and \\$$ y", "$x$ and $$ y"],
    ["[ x^2 ] and (x^2) and [y]", "[ x^2 ] and (x^2) and [y]"],
    ["[\ny=f(x)\n]", "[\ny=f(x)\n]"],
    ["\\\\(x\\\\)", "\\(x\\)"],
    ["\\(\\) and $$ $$", "() and $$ $$"],
  ])("leaves %j literal", (source, text) => {
    const root = show(source);
    expect(formulas(root)).toEqual([]);
    expect(root.textContent).toBe(text);
  });

  it("leaves inline code and fenced examples literal", async () => {
    const fenced = "\\[\ny=x\n\\]\n$$z$$ \\(a\\) $b$";
    const root = show(
      `Use \`\\(x\\)\`, \`$x$\`, \\[ and \`\\]\`.\n\n\`\`\`latex\n${fenced}\n\`\`\`\n\n    \\[i\\]`
    );
    expect(formulas(root)).toEqual([]);
    expect(
      [...root.querySelectorAll("p code")].map((el) => el.textContent)
    ).toEqual(["\\(x\\)", "$x$", "\\]"]);
    await waitFor(() => {
      expect(screen.getByTestId("code-snippet")).toHaveTextContent(fenced, {
        normalizeWhitespace: false,
      });
    });
    expect(root.querySelector("pre:last-child code")?.textContent).toBe(
      "\\[i\\]\n"
    );
  });

  it("keeps adjacent links, prices in links, and diagrams working", async () => {
    requestMermaidSvgMock.mockResolvedValue('<svg viewBox="0 0 10 10"></svg>');
    const root = show(
      "\\(a\\)[docs](https://example.com/a)$b$ [cost $5](https://example.com/x$y)\n\n\\[c\\]\n```mermaid\nflowchart LR\n  A --> B\n```\n$$d$$"
    );
    expect(screen.getByRole("link", { name: "docs" })).toHaveAttribute(
      "href",
      "https://example.com/a"
    );
    expect(screen.getByRole("link", { name: "cost $5" })).toHaveAttribute(
      "href",
      "https://example.com/x$y"
    );
    await waitFor(() => {
      expect(screen.getByTitle("Mermaid diagram")).toBeInTheDocument();
    });
    expect(formulas(root)).toEqual([
      inline("a"),
      inline("b"),
      display("c"),
      display("d"),
    ]);
  });

  it("reads escaped brackets in a link label as brackets, not math", () => {
    const root = show(
      "[Ship \\[it\\] and \\[that\\]](https://example.com/a) \\[x\\] [docs](https://example.com/b)"
    );
    expect(
      screen.getByRole("link", { name: "Ship [it] and [that]" })
    ).toHaveAttribute("href", "https://example.com/a");
    expect(screen.getByRole("link", { name: "docs" })).toBeInTheDocument();
    expect(formulas(root)).toEqual([display("x")]);
  });

  it("scrolls wide display math in its own box", () => {
    const rule = /\.markdown-math--display \{([^}]*)\}/.exec(mathCss)?.[1];
    expect(rule).toMatch(/display: block/);
    expect(rule).toMatch(/max-width: 100%/);
    expect(rule).toMatch(/overflow: auto hidden/);
  });
});

function must<T>(value: T | null | undefined): T {
  if (value === null || value === undefined)
    throw new Error("Expected a value");
  return value;
}
