import { cleanup, render, screen } from "@testing-library/react";
import { expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { ChatHeader } from "./ChatHeader";
import type { Level } from "../../bindings";

const SLUGS = gs.sampledFrom(["vertebrae", "sacrum", "a-very-long-project-name"]);

test("the header reads title, project, then the entity id and worktree when present", () => {
  hegel.test((tc) => {
    const projectLabel = tc.draw(SLUGS);
    const entity = tc.draw(gs.booleans()) ? { id: "edb62f6f-8c9b-40cd-8f8d-e3ac601263e7", level: tc.draw(gs.sampledFrom<Level>(["epic", "ticket", "task"])) } : null;
    const wtName = tc.draw(gs.booleans()) ? tc.draw(gs.sampledFrom(["vertebrae-edb62f6f", "feature-x"])) : null;
    const worktree = wtName ? { slug: wtName, path: `/work/${wtName}` } : null;

    render(<ChatHeader label="Chat title" attention={{ state: "idle", reason: null, since: null }} isClosing={false} canStopGeneration={false} onClearMessages={() => undefined} onStopGeneration={() => undefined} projectLabel={projectLabel} entity={entity} worktree={worktree} />);
    try {
      const order = [screen.getByTestId("local-chat-title-button"), screen.getByTestId("local-chat-project-context"), screen.queryByTestId("chat-header-entity-id"), screen.queryByTestId("local-chat-worktree-context")]
        .filter((p): p is HTMLElement => p !== null)
        .sort((a, b) => (a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING ? -1 : 1))
        .map((p) => p.dataset.testid ?? "");
      expect(order).toEqual(["local-chat-title-button", "local-chat-project-context", ...(entity ? ["chat-header-entity-id"] : []), ...(worktree ? ["local-chat-worktree-context"] : [])]);
      expect(screen.getByRole("note", { name: `Project: ${projectLabel}` })).toHaveTextContent(projectLabel);
      if (worktree) expect(screen.getByRole("note", { name: `Worktree: ${worktree.slug}` })).toHaveAttribute("title", `Worktree: ${worktree.path}`);
    } finally { cleanup(); }
  });
});
