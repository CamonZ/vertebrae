import { describe, expect, it } from "vitest";
import tokensCss from "../../styles/tokens.css?raw";
import threadCss from "./thread.css?raw";

const rules = [...threadCss.replace(/\/\*[\s\S]*?\*\//g, "").matchAll(/([^{}]+)\{([^}]*)\}/g)].map(
  ([, selector = "", body = ""]) => ({ selectors: selector.split(",").map((p) => p.trim()), body })
);

const declaration = (body: string, prop: string) =>
  new RegExp(`(?:^|;)\\s*${prop}\\s*:\\s*([^;]+)`).exec(body)?.at(1)?.trim();

const inlineCodeRules = rules.filter(({ selectors }) =>
  selectors.some((s) => /(^|\s)code$/.test(s) && !s.includes(".group"))
);

describe("thread.css inline code & tokens", () => {
  it("styles agent/user inline code from configured tokens without accent color", () => {
    const selectors = inlineCodeRules.flatMap((r) => r.selectors);
    expect(selectors).toContain(".evprose code");
    expect(selectors).toContain(".evrow--user .ev-text .markdown-content code");
    for (const rule of inlineCodeRules) {
      expect(declaration(rule.body, "color")).toBe("var(--inline-code-fg)");
      expect(declaration(rule.body, "background")).toBe("var(--inline-code-bg)");
    }
    const offending = rules.filter(
      ({ selectors: sels, body }) => sels.some((s) => /(^|\s)(code|a)$/.test(s)) && /var\(--accent/.test(body)
    );
    expect(offending).toEqual([]);
  });

  it("colors links with the configured inline code text color", () => {
    const linkFg = [...tokensCss.replace(/\/\*[\s\S]*?\*\//g, "").matchAll(/^\s*:root\s*\{([^}]*)\}/gm)]
      .map(([, body = ""]) => declaration(body, "--link-fg"))
      .find(Boolean);
    expect(linkFg).toBe("var(--inline-code-fg)");
  });
});
