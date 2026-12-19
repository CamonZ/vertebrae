import { describe, expect, it } from "vitest";
import { findQuoteRange } from "./commentHighlight";

const mount = (html: string) => { const el = document.createElement("div"); el.innerHTML = html; document.body.append(el); return el; };

describe("findQuoteRange", () => {
  it("spans blocks across whitespace, disambiguates by context, and returns null on miss", () => {
    const r1 = mount('<div data-local-chat-assistant-response-id="r1"><p>First point.</p>\n<ul><li>Second point.</li></ul></div>');
    expect(findQuoteRange(r1, { responseId: "r1", quote: "point.\n\nSecond", contextBefore: "First ", contextAfter: " point." })?.toString().replace(/\s+/g, "")).toBe("point.Second");
    r1.remove();

    const r2 = mount('<div data-local-chat-assistant-response-id="r1"><p>alpha the parser. beta the parser.</p></div>');
    expect(findQuoteRange(r2, { responseId: "r1", quote: "the parser", contextBefore: "beta ", contextAfter: "." })?.startOffset).toBe("alpha the parser. beta ".length);
    expect(findQuoteRange(r2, { responseId: "r2", quote: "the parser", contextBefore: "", contextAfter: "" })).toBeNull();
    expect(findQuoteRange(r2, { responseId: "r1", quote: "Bye", contextBefore: "", contextAfter: "" })).toBeNull();
    r2.remove();
  });
});
