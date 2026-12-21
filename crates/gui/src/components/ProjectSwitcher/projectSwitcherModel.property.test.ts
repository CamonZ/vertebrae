import { expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { SavedProject } from "../../bindings";
import { wrapIndex } from "../CommandPalette/paletteModel";
import {
  defaultChatProjectIndex,
  defaultSwitchIndex,
  filterProjects,
  homeRelativePath,
  isCurrentEntry,
  isProjectSwitcherShortcut,
  middleTruncate,
  orderProjects,
  parseProjectUses,
  pickerEntries,
  serializeProjectUses,
} from "./projectSwitcherModel";

const HOME = "/Users/dev";

const slugs = gs.arrays(
  gs.text({ alphabet: "elixr-23", minSize: 1, maxSize: 6 }),
  {
    unique: true,
    maxSize: 8,
  }
);

const folder = gs.sampledFrom([
  HOME,
  `${HOME}/Code`,
  "/opt/work",
  "/Users/devops",
]);

function drawProjects(tc: hegel.TestCase): SavedProject[] {
  return tc.draw(slugs).map((slug) => ({
    slug,
    project_id: slug,
    path: `${tc.draw(folder)}/${slug}`,
  }));
}

function drawUses(tc: hegel.TestCase, projects: SavedProject[]) {
  const uses = new Map<string, number>();
  for (const project of projects) {
    if (tc.draw(gs.booleans())) {
      uses.set(
        project.slug,
        tc.draw(gs.integers({ minValue: 0, maxValue: 4 }))
      );
    }
  }
  return uses;
}

function takeFirst<T>(pool: T[], precedes: (a: T, b: T) => boolean): T {
  const best = pool.reduce((winner, candidate) =>
    precedes(candidate, winner) ? candidate : winner
  );
  pool.splice(pool.indexOf(best), 1);
  return best;
}

function orderOracle(projects: SavedProject[], uses: Map<string, number>) {
  const alphabetical = (a: SavedProject, b: SavedProject) =>
    a.slug.localeCompare(b.slug) < 0 ||
    (a.slug === b.slug && a.path.localeCompare(b.path) < 0);
  const recent = (a: SavedProject, b: SavedProject) => {
    const difference = (uses.get(a.slug) ?? 0) - (uses.get(b.slug) ?? 0);
    return difference > 0 || (difference === 0 && alphabetical(a, b));
  };

  const used = projects.filter((project) => uses.has(project.slug));
  const unused = projects.filter((project) => !uses.has(project.slug));
  const ordered: SavedProject[] = [];

  while (used.length) ordered.push(takeFirst(used, recent));
  while (unused.length) ordered.push(takeFirst(unused, alphabetical));

  return ordered;
}

test("recently used projects lead, newest first, then the rest alphabetically", () => {
  hegel.test((tc) => {
    const projects = drawProjects(tc);
    const uses = drawUses(tc, projects);

    expect(orderProjects(projects, uses)).toEqual(orderOracle(projects, uses));
  });
});

test("filtering keeps order and keeps exactly the projects whose name or folder holds every token", () => {
  hegel.test((tc) => {
    const projects = drawProjects(tc);
    const query = tc.draw(gs.text({ alphabet: "elix~/C ", maxSize: 6 }));
    const tokens = query.toLowerCase().split(/\s+/).filter(Boolean);
    const matches = (project: SavedProject) =>
      tokens.every((token) =>
        [project.slug, project.path, homeRelativePath(project.path, HOME)].some(
          (field) => field.toLowerCase().includes(token)
        )
      );

    const visible = filterProjects(projects, query, HOME);

    expect(visible).toEqual(projects.filter(matches));
  });
});

test("a folder under home reads from ~ and expands back to itself; others are untouched", () => {
  hegel.test((tc) => {
    const home = tc.draw(gs.sampledFrom([HOME, `${HOME}/`, null]));
    const path = `${tc.draw(folder)}/${tc.draw(gs.text({ alphabet: "ab-", maxSize: 4 }))}`;

    const shown = homeRelativePath(path, home);
    const underHome =
      home !== null && (path === HOME || path.startsWith(`${HOME}/`));

    expect(shown.startsWith("~")).toBe(underHome);
    expect(underHome ? shown.replace(/^~/, HOME) : shown).toBe(path);
  });
});

test("middle truncation fits the budget and keeps both ends, favouring the tail", () => {
  hegel.test((tc) => {
    const text = tc.draw(gs.text({ maxSize: 60 }));
    const max = tc.draw(gs.integers({ minValue: 2, maxValue: 50 }));
    const characters = Array.from(text);

    const shown = Array.from(middleTruncate(text, max));

    if (characters.length <= max) {
      expect(shown.join("")).toBe(text);
      return;
    }

    const cut = shown.indexOf("…", Math.floor((max - 1) / 3));
    const head = shown.slice(0, cut);
    const tail = shown.slice(cut + 1);

    expect(shown).toHaveLength(max);
    expect(characters.slice(0, head.length)).toEqual(head);
    expect(characters.slice(characters.length - tail.length)).toEqual(tail);
    expect(tail.length).toBeGreaterThanOrEqual(head.length);
  });
});

test("stored project uses survive a round trip and anything else reads as none", () => {
  hegel.test((tc) => {
    const uses = new Map(
      tc
        .draw(slugs)
        .map((slug) => [slug, tc.draw(gs.integers({ minValue: 0 }))] as const)
    );
    const garbage = tc.draw(gs.text({ maxSize: 20 }));

    expect(parseProjectUses(serializeProjectUses(uses))).toEqual(uses);
    for (const value of parseProjectUses(garbage).values()) {
      expect(Number.isFinite(value)).toBe(true);
    }
  });
});

function drawCurrentPath(tc: hegel.TestCase, projects: SavedProject[]) {
  const paths = [...projects.map((project) => project.path), "/elsewhere"];
  return tc.draw(gs.optional(gs.sampledFrom(paths)));
}

test("All projects leads the switcher, matches like any name, and never joins the new-chat picker", () => {
  hegel.test((tc) => {
    const projects = drawProjects(tc);
    const query = tc.draw(gs.sampledFrom(["", " ", "all", "PROJ", "all proj", "elixr"]));
    const offered = tc.draw(gs.booleans());
    const tokens = query.toLowerCase().split(/\s+/).filter(Boolean);
    const matches = tokens.every((token) => "all projects".includes(token));

    const entries = pickerEntries(projects, query, offered);
    const listed = entries.flatMap((entry) =>
      entry.kind === "project" ? [entry.project] : []
    );

    expect(listed).toEqual(projects);
    expect(entries.length - listed.length).toBe(offered && matches ? 1 : 0);
    expect(entries.findIndex((entry) => entry.kind === "all")).toBeLessThan(1);
  });
});

test("exactly one scope is current: All projects, or the project on screen", () => {
  hegel.test((tc) => {
    const projects = drawProjects(tc);
    const currentPath = drawCurrentPath(tc, projects);
    const allProjects = tc.draw(gs.booleans());

    const current = pickerEntries(projects, "", true).filter((entry) =>
      isCurrentEntry(entry, currentPath, allProjects)
    );
    const expected = allProjects
      ? [{ kind: "all" }]
      : projects
          .filter((project) => project.path === currentPath)
          .map((project) => ({ kind: "project", project }));

    expect(current).toEqual(expected);
  });
});

test("the switcher opens on a project to switch to, and a search may land on All projects", () => {
  hegel.test((tc) => {
    const projects = drawProjects(tc);
    const currentPath = drawCurrentPath(tc, projects);
    const allProjects = tc.draw(gs.booleans());
    const query = tc.draw(gs.sampledFrom(["", "all"]));

    const entries = pickerEntries(projects, query, true);
    const isCurrent = (entry: (typeof entries)[number]) =>
      isCurrentEntry(entry, currentPath, allProjects);
    const eligible = entries.filter(
      (entry) => !isCurrent(entry) && (query !== "" || entry.kind !== "all")
    );

    const landed = entries[defaultSwitchIndex(entries, query, isCurrent)];

    expect(landed).toEqual(eligible.at(0) ?? entries[0]);
  });
});

test("the new-chat picker opens on the most recently used project, else the last concrete one", () => {
  hegel.test((tc) => {
    const projects = drawProjects(tc);
    const uses = drawUses(tc, projects);
    const currentPath = drawCurrentPath(tc, projects);

    const ordered = orderOracle(projects, uses);
    const entries = pickerEntries(ordered, "", false);
    const mostRecent = ordered.find((project) => uses.has(project.slug));
    const lastConcrete = ordered.find((project) => project.path === currentPath);
    const expected = mostRecent ?? lastConcrete ?? ordered.at(0);

    const landed = entries[defaultChatProjectIndex(entries, uses, currentPath)];

    expect(landed).toEqual(expected && { kind: "project", project: expected });
  });
});

test("arrow keys wrap around the list and undo each other", () => {
  hegel.test((tc) => {
    const length = tc.draw(gs.integers({ minValue: 1, maxValue: 20 }));
    const index = tc.draw(gs.integers({ minValue: 0, maxValue: length - 1 }));
    const step = tc.draw(gs.sampledFrom([1, -1]));

    const next = wrapIndex(index, step, length);

    expect(next).toBeGreaterThanOrEqual(0);
    expect(next).toBeLessThan(length);
    expect(wrapIndex(next, -step, length)).toBe(index);
  });
});

test("only a bare Command or Control O opens the switcher", () => {
  hegel.test((tc) => {
    const event = {
      key: tc.draw(gs.sampledFrom(["o", "O", "k", "p"])),
      metaKey: tc.draw(gs.booleans()),
      ctrlKey: tc.draw(gs.booleans()),
      shiftKey: tc.draw(gs.booleans()),
      altKey: tc.draw(gs.booleans()),
    };
    const bare =
      (event.metaKey || event.ctrlKey) && !event.shiftKey && !event.altKey;

    expect(isProjectSwitcherShortcut(event)).toBe(
      bare && event.key.toLowerCase() === "o"
    );
  });
});
