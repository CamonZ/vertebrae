import { act, render, screen } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { MarkdownContent } from "./MarkdownContent";

const loaded = vi.hoisted(() => vi.fn());
vi.mock("./MarkdownMath", async (importOriginal) => {
  loaded();
  return importOriginal();
});

it("loads KaTeX only for a message with an equation, showing its source meanwhile", async () => {
  const { container, rerender } = render(
    <MarkdownContent
      text={"Costs $10 and $20, [link](https://example.com), `\\(x\\)`"}
    />
  );
  await act(() => vi.dynamicImportSettled());
  expect(loaded).not.toHaveBeenCalled();

  rerender(<MarkdownContent text={"So \\(x^2\\) holds"} />);
  expect(container.textContent).toBe("So \\(x^2\\) holds");
  expect(await screen.findByRole("math")).toHaveAttribute("aria-label", "x^2");
  expect(loaded).toHaveBeenCalledOnce();
});
