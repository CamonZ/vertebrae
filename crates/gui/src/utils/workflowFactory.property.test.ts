import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { test } from "vitest";
import { factoryScopeOf, filterByFactory } from "./workflowFactory";

const factories = gs.sampledFrom<string | null>([null, "", "Delivery", "Review", "delivery"]);

test("a workflow's own factory scope shows it and exactly its factory peers", () => {
  hegel.test((tc) => {
    const workflows = tc.draw(gs.arrays(gs.record({ factory_name: factories }), { minSize: 1, maxSize: 6 }));
    const selected = tc.draw(gs.sampledFrom(workflows));

    const shown = filterByFactory(workflows, factoryScopeOf(selected.factory_name));

    if (!shown.includes(selected)) throw new Error("the selected workflow must be visible in its own factory scope");
    if (!shown.every((workflow) => workflow.factory_name === selected.factory_name)) {
      throw new Error("the scope must show only workflows from the selected workflow's factory");
    }
    if (shown.length !== workflows.filter((workflow) => workflow.factory_name === selected.factory_name).length) {
      throw new Error("the scope must show every workflow from the selected workflow's factory");
    }
  });
});
