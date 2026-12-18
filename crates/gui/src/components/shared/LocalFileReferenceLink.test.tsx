import { beforeEach, describe, expect, it, vi } from "vitest";
import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { commands } from "../../bindings";
import { usePreferencesStore } from "../../stores/preferencesStore";
import { LocalFileReferenceLink } from "./LocalFileReferenceLink";

vi.mock("../../bindings", () => ({
  commands: {
    openLocalFile: vi.fn().mockResolvedValue({ status: "ok", data: null }),
  },
}));

describe("LocalFileReferenceLink", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    usePreferencesStore.setState({ externalEditor: "" });
  });

  it("passes the bare path, location suffix, and configured editor separately", async () => {
    const user = userEvent.setup();
    usePreferencesStore.setState({ externalEditor: "app:/Applications/Visual Studio Code.app" });

    render(
      <LocalFileReferenceLink
        projectRoot="/repo"
        reference={{
          path: "src/main.ts",
          line: 12,
          column: 4,
        }}
      >
        src/main.ts:12:4
      </LocalFileReferenceLink>
    );

    await user.click(screen.getByTestId("local-file-reference-link"));

    expect(commands.openLocalFile).toHaveBeenCalledWith({
      projectRoot: "/repo",
      path: "src/main.ts",
      line: 12,
      column: 4,
      editor: "app:/Applications/Visual Studio Code.app",
    });
  });

  it("uses the operating system handler when no editor is configured", async () => {
    const user = userEvent.setup();

    render(
      <LocalFileReferenceLink
        projectRoot="/repo"
        reference={{ path: "src/main.ts", line: null, column: null }}
      >
        src/main.ts
      </LocalFileReferenceLink>
    );

    await user.click(screen.getByTestId("local-file-reference-link"));

    expect(commands.openLocalFile).toHaveBeenCalledWith({
      projectRoot: "/repo",
      path: "src/main.ts",
      line: null,
      column: null,
      editor: null,
    });
  });

  it("shares the inline code colors from Appearance settings", () => {
    render(
      <LocalFileReferenceLink
        projectRoot="/repo"
        reference={{ path: "a.ts", line: null, column: null }}
      >
        a.ts
      </LocalFileReferenceLink>
    );

    const link = screen.getByRole("button", { name: "a.ts" });
    expect(link).toHaveClass(
      "text-[var(--inline-code-fg)]",
      "bg-[var(--inline-code-bg)]"
    );
  });
});
