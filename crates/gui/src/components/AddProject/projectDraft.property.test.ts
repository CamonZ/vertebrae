import { expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { BackendProject, ProjectNameCheck } from "../../bindings";
import {
  backendProject,
  canAddProject,
  EMPTY_PROJECT_DRAFT,
  isProjectDraftTouched,
  nameProblem,
  projectName,
  projectPrefix,
  ticketNumbering,
  withFolder,
  withName,
  withPrefix,
} from "./projectDraft";
import { prefixProblem, suggestPrefix } from "./ticketPrefix";

const FOLDERS = [
  { path: "/Users/dev/Code/alpha", name: "alpha" },
  { path: "/Users/dev/Code/My App/", name: "My App" },
  { path: "C:\\work\\beta", name: "beta" },
];

const folders = gs.sampledFrom(FOLDERS);
const names = gs.sampledFrom(["", "   ", "gamma", " padded "]);

const prefixes = gs.sampledFrom(["", "on", "GAM", "1st"]);

const backendProjects = gs.sampledFrom<BackendProject | undefined>([
  undefined,
  { slug: "alpha", key_prefix: null },
  { slug: "alpha", key_prefix: "VTB" },
]);

const checks = gs.sampledFrom<ProjectNameCheck | undefined>([
  undefined,
  { status: "available", slug: "alpha" },
  { status: "already_added", slug: "alpha" },
  { status: "taken", slug: "alpha", path: "/elsewhere/alpha" },
  { status: "unusable" },
]);

test("the name follows the folder until the user types one", () => {
  hegel.test((tc) => {
    let draft = EMPTY_PROJECT_DRAFT;
    const model = { path: null as string | null, name: "", typed: false };

    for (let step = tc.draw(gs.integers({ minValue: 1, maxValue: 10 })); step > 0; step--) {
      if (tc.draw(gs.booleans())) {
        const folder = tc.draw(folders);
        draft = withFolder(draft, folder.path);
        model.path = folder.path;

        if (!model.typed || model.name.trim() === "") {
          model.name = folder.name;
          model.typed = false;
        }
      } else {
        model.name = tc.draw(names);
        model.typed = true;
        draft = withName(draft, model.name);
      }

      expect(draft.path).toBe(model.path);
      expect(projectName(draft)).toBe(model.name);
      expect(isProjectDraftTouched(draft)).toBe(model.path !== null || model.name.trim() !== "");
    }
  });
});

const nameIsBlocked = (name: string, check: ProjectNameCheck | undefined) =>
  name.trim() === "" || check?.status === "taken" || check?.status === "unusable";

test("a project can be added exactly when a folder is chosen and neither its name nor its prefix has a problem", () => {
  hegel.test((tc) => {
    const check = tc.draw(checks);
    const chosen = tc.draw(gs.booleans());
    const name = tc.draw(names);

    const base = chosen ? withFolder(EMPTY_PROJECT_DRAFT, tc.draw(folders).path) : EMPTY_PROJECT_DRAFT;
    const prefix = tc.draw(prefixes);
    const existing = tc.draw(backendProjects);
    const draft = withPrefix(withName(base, name), prefix);

    const blocked = nameIsBlocked(name, check);
    const badPrefix = !existing?.key_prefix && prefix === "1st";

    expect(canAddProject(draft, check, existing)).toBe(chosen && !blocked && !badPrefix);
    expect(nameProblem(draft, check) !== undefined).toBe(chosen && blocked);
  });
});

function expectedPrefix(name: string, typed: string | null, existing: BackendProject | undefined) {
  if (existing?.key_prefix) return existing.key_prefix;
  if (typed !== null) return typed.toUpperCase();

  return existing ? "" : suggestPrefix(name);
}

test("the prefix follows the name until the user types one, and never overrides the backend's", () => {
  hegel.test((tc) => {
    let draft = withFolder(EMPTY_PROJECT_DRAFT, tc.draw(folders).path);
    let typed: string | null = null;

    for (let step = tc.draw(gs.integers({ minValue: 1, maxValue: 8 })); step > 0; step--) {
      if (tc.draw(gs.booleans())) {
        draft = withName(draft, tc.draw(names));
      } else {
        typed = tc.draw(prefixes);
        draft = withPrefix(draft, typed);
      }

      const existing = tc.draw(backendProjects);
      const expected = expectedPrefix(projectName(draft), typed, existing);

      expect(projectPrefix(draft, existing)).toBe(expected);
      expect(ticketNumbering(draft, existing)).toEqual({
        key_prefix: expected === "" ? null : expected,
        number_existing: existing !== undefined,
      });
      if (typed === null) expect(prefixProblem(projectPrefix(draft, existing))).toBeUndefined();
    }
  });
});

test("a backend project is matched only when the name can be used", () => {
  hegel.test((tc) => {
    const check = tc.draw(checks);
    const listed = tc.draw(gs.booleans());
    const alpha: BackendProject = { slug: "alpha", key_prefix: "ALP" };
    const usable = check?.status === "available" || check?.status === "already_added";

    const found = backendProject(listed ? [{ slug: "beta", key_prefix: null }, alpha] : undefined, check);

    expect(found).toBe(listed && usable ? alpha : undefined);
  });
});
