import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { afterEach, expect, test, vi } from "vitest";
import {
  CONVERSATION_SCOPE_KEY,
  loadConversationScope,
  type ConversationScope,
} from "./conversationScope";
import { selectProjectScope } from "./projectLifecycle";
import {
  getSelectedProjectScope,
  setConversationScope,
  showsAllProjects,
  useProjectScopeStore,
} from "./projectSelection";

const ACTIONS = ["choose-all", "choose-project", "restart"] as const;

const projectScope = (project_id: string) => ({
  connection_id: "connection",
  project_id,
});

function restart() {
  useProjectScopeStore.setState({ conversationScope: "project" });
  useProjectScopeStore.setState({ conversationScope: loadConversationScope() });
}

afterEach(() => {
  vi.restoreAllMocks();
  localStorage.clear();
  setConversationScope("project");
});

test("All projects lasts through restarts until a project is chosen, and never replaces the concrete project", () => {
  hegel.test((tc) => {
    localStorage.clear();
    useProjectScopeStore.setState({ conversationScope: "project" });
    selectProjectScope({ scope: projectScope("start"), same_connection: true });

    const model: { scope: ConversationScope; project: string } = {
      scope: "project",
      project: "start",
    };

    for (const action of tc.draw(gs.arrays(gs.sampledFrom(ACTIONS), { maxSize: 12 }))) {
      if (action === "choose-all") {
        setConversationScope("all");
        model.scope = "all";
      } else if (action === "choose-project") {
        model.project = tc.draw(gs.sampledFrom(["start", "vertebrae", "sacrum"]));
        model.scope = "project";
        selectProjectScope({ scope: projectScope(model.project), same_connection: true });
      } else {
        restart();
      }

      expect(showsAllProjects()).toBe(model.scope === "all");
      expect(getSelectedProjectScope()?.project_id).toBe(model.project);
    }
  });
});

test("anything but the stored All projects value reads as the single project", () => {
  hegel.test((tc) => {
    const stored = tc.draw(gs.oneOf(gs.text({ maxSize: 8 }), gs.just("all"), gs.just("project")));
    localStorage.setItem(CONVERSATION_SCOPE_KEY, stored);

    expect(loadConversationScope()).toBe(stored === "all" ? "all" : "project");
  });
});

test("the scope still changes when storage is unavailable", () => {
  vi.spyOn(console, "warn").mockImplementation(() => undefined);
  vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
    throw new Error("denied");
  });

  setConversationScope("all");

  expect(showsAllProjects()).toBe(true);
});
