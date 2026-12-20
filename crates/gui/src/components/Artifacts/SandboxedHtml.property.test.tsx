import { describe, expect, test } from "vitest";
import { render, screen } from "@testing-library/react";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { previewDocument } from "./sandboxedDocument";
import { SandboxedHtml } from "./SandboxedHtml";

const HOSTILE_PIECES = [
  "<script>parent.postMessage('x', '*'); fetch('https://example.com')</script>",
  '<meta http-equiv="refresh" content="0;url=https://example.com">',
  '<meta http-equiv="Content-Security-Policy" content="default-src *">',
  '<base href="https://example.com/" target="_top">',
  '<a href="https://example.com" target="_top">away</a>',
  '<form action="https://example.com" target="_parent"><button>go</button></form>',
  '<img src="https://example.com/pixel.png">',
  "<head><title>t</title></head>",
  "<p>plain text</p>",
  "<style>p { color: red }</style>",
] as const;

function parse(html: string): Document {
  return new DOMParser().parseFromString(html, "text/html");
}

describe("sandboxed HTML preview", () => {
  test("any document keeps only the preview's own policy and base", () => {
    hegel.test(
      (tc) => {
        const pieces = tc.draw(
          gs.arrays(gs.sampledFrom(HOSTILE_PIECES), { maxSize: 8 })
        );
        const preview = parse(previewDocument(pieces.join("\n")));

        const policy = preview.head.firstElementChild;
        const base = policy?.nextElementSibling;
        expect(policy?.getAttribute("http-equiv")).toBe(
          "Content-Security-Policy"
        );
        expect(policy?.getAttribute("content")).toContain("default-src 'none'");
        expect(base?.getAttribute("target")).toBe("_blank");

        expect(preview.querySelectorAll("meta[http-equiv]")).toHaveLength(1);
        expect(preview.querySelectorAll("base")).toHaveLength(1);
        expect(base?.hasAttribute("href")).toBe(false);
        expect(preview.querySelectorAll("[target]")).toHaveLength(1);
      },
      { testCases: 200 }
    );
  });

  test("the frame grants no capabilities", () => {
    render(
      <SandboxedHtml
        html="<script>window.top.location = 'https://example.com'</script>"
        title="page.html"
      />
    );

    const frame = screen.getByTitle("page.html");

    expect(frame).toHaveAttribute("sandbox", "");
    expect(frame).toHaveAttribute("referrerpolicy", "no-referrer");
  });
});
