import { fireEvent } from "@testing-library/react";
import { vi } from "vitest";

export function endPanelMotion(): void {
  for (const panel of document.querySelectorAll("[data-motion]")) {
    fireEvent.transitionEnd(panel);
  }
}

export function preferReducedMotion(reduced: boolean): void {
  vi.mocked(window.matchMedia).mockImplementation((query: string) => ({
    matches: reduced && query.includes("reduce"),
    media: query,
    onchange: null,
    addListener: vi.fn(),
    removeListener: vi.fn(),
    addEventListener: vi.fn(),
    removeEventListener: vi.fn(),
    dispatchEvent: vi.fn(),
  }));
}
