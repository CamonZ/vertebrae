import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { cleanup } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import type { Level } from "../../bindings";
import { render, screen } from "../../test/test-utils";
import { emptyChatAssociation } from "../../utils/chatAssociation/defaultWorktree";
import { GateChatContext } from "./GateChatContext";

const live = vi.hoisted(() => ({ title: null as string | null }));

vi.mock("../../query/projectTarget", async (original) => ({
  ...(await original<typeof import("../../query/projectTarget")>()),
  useProjectQueryTarget: () => ({ canQuery: true, scope: null }),
}));

vi.mock("../../hooks/useTask", () => ({
  useTask: () => ({ task: live.title ? { title: live.title } : null }),
}));

const LEVELS = gs.sampledFrom<Level>(["epic", "ticket", "task"]);
const SOURCES = gs.sampledFrom(["run", "user", undefined] as const);

it("names the linked entity, or says why there is none, beside the provider and model", () => {
  hegel.test((tc) => {
    const ticketId = tc.draw(gs.sampledFrom([null, "25a481fb-35b1-420f"]));
    const ticketTitle = ticketId && tc.draw(gs.sampledFrom([null, "Ship the gate"]));
    live.title = tc.draw(gs.sampledFrom([null, "Ship the renamed gate"]));
    const entityLevel = tc.draw(LEVELS);
    const entitySource = tc.draw(SOURCES);
    const record = { ...emptyChatAssociation, ticketId, ticketTitle, entityLevel, ...(entitySource && { entitySource }) };

    render(
      <GateChatContext
        association={{ record, diagnostic: null, correct: vi.fn() }}
        projectPath="/repo"
        providerLabel="Anthropic"
        modelLabel="Sonnet 5.5"
      />
    );

    try {
      const bar = screen.getByTestId("gate-chat-context");
      expect(bar).toHaveTextContent("Anthropic · Sonnet 5.5");

      const link = screen.queryByTestId("vtb-entity-link");
      if (ticketId) {
        expect(link).toHaveAttribute("data-vtb-entity-id", ticketId);
        expect(link).toHaveAttribute("data-vtb-entity-type", entityLevel);
        expect(link).toHaveTextContent(live.title ?? ticketTitle ?? "25a481fb");
      } else {
        expect(link).toBeNull();
        expect(bar).toHaveTextContent(entitySource === "run" ? "Couldn’t link this run’s" : "Not linked to");
      }
    } finally {
      cleanup();
    }
  });
});
