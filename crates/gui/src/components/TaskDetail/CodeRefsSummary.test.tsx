import { describe, it, expect } from "vitest";
import { screen } from "@testing-library/react";
import { render } from "../../test/test-utils";
import { CodeRefsSummary } from "./CodeRefsSummary";
import type { CodeRef } from "../../bindings";

const makeRef = (path: string, overrides: Partial<CodeRef> = {}): CodeRef => ({
  path,
  line_start: null,
  line_end: null,
  name: null,
  description: null,
  ...overrides,
});

describe("CodeRefsSummary", () => {
  it("shows empty message when no code refs", () => {
    render(<CodeRefsSummary codeRefs={[]} />);
    expect(screen.getByText("No code references")).toBeInTheDocument();
  });

  it("renders file names, line ranges, single lines, names, and copy buttons", () => {
    render(
      <CodeRefsSummary
        codeRefs={[
          makeRef("src/components/App.tsx"),
          makeRef("src/main.rs", { line_start: 42, line_end: 50 }),
          makeRef("src/lib.rs", { line_start: 10, line_end: 10 }),
          makeRef("src/service.rs", { line_start: 5, name: "ServiceImpl" }),
        ]}
      />,
    );

    expect(screen.getByText("App.tsx")).toBeInTheDocument();
    expect(screen.getByText("main.rs")).toBeInTheDocument();
    expect(screen.getByText("L42-50")).toBeInTheDocument();
    expect(screen.getByText("L10")).toBeInTheDocument();
    expect(screen.getByText("L5")).toBeInTheDocument();
    expect(screen.getByText("ServiceImpl")).toBeInTheDocument();
    expect(screen.getAllByRole("button", { name: /copy path/i })).toHaveLength(4);
  });
});
