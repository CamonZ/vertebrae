import { cleanup, render, screen } from "@testing-library/react";
import { expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { ChatHeader } from "./ChatHeader";
import type { Level } from "../../bindings";

const slug = gs.sampledFrom([
  "vertebrae",
  "sacrum",
  "a-very-long-project-name",
]);

const drawEntity = (tc: hegel.TestCase) =>
  tc.draw(gs.booleans())
    ? {
        id: "edb62f6f-8c9b-40cd-8f8d-e3ac601263e7",
        level: tc.draw(gs.sampledFrom<Level>(["epic", "ticket", "task"])),
      }
    : null;

const drawWorktree = (tc: hegel.TestCase) => {
  if (!tc.draw(gs.booleans())) return null;

  const name = tc.draw(gs.sampledFrom(["vertebrae-edb62f6f", "feature-x"]));
  return { slug: name, path: `/work/${name}` };
};

function identityOrder(): string[] {
  const parts = [
    screen.getByTestId("local-chat-title-button"),
    screen.getByTestId("local-chat-project-context"),
    screen.queryByTestId("chat-header-entity-id"),
    screen.queryByTestId("local-chat-worktree-context"),
  ].filter((part): part is HTMLElement => part !== null);

  return parts
    .sort((a, b) =>
      a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING ? -1 : 1
    )
    .map((part) => part.dataset.testid ?? "");
}

test("the header reads title, project, then the entity id and worktree when present", () => {
  hegel.test((tc) => {
    const projectLabel = tc.draw(slug);
    const entity = drawEntity(tc);
    const worktree = drawWorktree(tc);

    render(
      <ChatHeader
        label="Chat title"
        attention={{ state: "idle", reason: null, since: null }}
        isClosing={false}
        canStopGeneration={false}
        onClearMessages={() => undefined}
        onStopGeneration={() => undefined}
        projectLabel={projectLabel}
        entity={entity}
        worktree={worktree}
      />
    );

    try {
      expect(identityOrder()).toEqual([
        "local-chat-title-button",
        "local-chat-project-context",
        ...(entity ? ["chat-header-entity-id"] : []),
        ...(worktree ? ["local-chat-worktree-context"] : []),
      ]);
      expect(
        screen.getByRole("note", { name: `Project: ${projectLabel}` })
      ).toHaveTextContent(projectLabel);
      if (worktree) {
        expect(
          screen.getByRole("note", { name: `Worktree: ${worktree.slug}` })
        ).toHaveAttribute("title", `Worktree: ${worktree.path}`);
      }
    } finally {
      cleanup();
    }
  });
});
