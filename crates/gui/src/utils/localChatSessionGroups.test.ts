import { describe, expect, it } from "vitest";
import type { SavedProject } from "../bindings";
import type { LocalChatSessionSummary } from "./localChatPersistence";
import {
  FALLBACK_CHAT_PROJECT_LABEL,
  LOCAL_CHAT_SESSION_ROW_LIMIT,
  filterLocalChatSessionGroups,
  groupLocalChatSessionsByProject,
  groupLocalChatSessionsByTicket,
  localChatSessionDisplayTitle,
  localChatSessionProjectDisplayName,
  normalizeLocalChatSessionQuery,
  projectLocalChatSessionGroups,
  type LocalChatSessionGroup,
} from "./localChatSessionGroups";

const projects: SavedProject[] = [
  { slug: "alpha", project_id: "project-alpha", path: "/work/alpha" },
  { slug: "beta", project_id: "project-beta", path: "/work/beta" },
];

const makeSummary = (
  id: string,
  projectPath: string | null,
  updatedAt: string,
  overrides: Partial<LocalChatSessionSummary> = {}
): LocalChatSessionSummary => ({
  id,
  label: id,
  harness: "claude",
  createdAt: "2026-01-01T00:00:00Z",
  updatedAt,
  projectPath,
  providerResumeId: null,
  messageCount: 1,
  lifecycle: "idle",
  ...overrides,
});

const makeGroup = (
  slug: "alpha" | "beta",
  sessions: LocalChatSessionSummary[],
  isCurrentProject = slug === "alpha"
): LocalChatSessionGroup => ({
  id: `project:${slug}`,
  label: slug,
  projectId: `project-${slug}`,
  projectPath: `/work/${slug}`,
  isCurrentProject,
  isFallback: false,
  sessions,
});

const makeRange = (count: number, prefix = "session", month = "01", titleFor?: (i: number) => string) =>
  Array.from({ length: count }, (_, i) =>
    makeSummary(`${prefix}-${String(i + 1)}`, `/work/${prefix === "alpha" ? "alpha" : "alpha"}`, `2026-${month}-${String(count - i).padStart(2, "0")}T00:00:00Z`, titleFor ? { title: titleFor(i) } : {})
  );

const ids = (groups: LocalChatSessionGroup[], idx = 0) => groups.at(idx)?.sessions.map((s) => s.id) ?? [];

describe("local chat session project grouping", () => {
  it.each([
    ["/work/alpha", "alpha"],
    ["/work/alpha/", "alpha"],
    ["C:\\work\\alpha", "alpha"],
    [null, FALLBACK_CHAT_PROJECT_LABEL],
    ["  ", FALLBACK_CHAT_PROJECT_LABEL],
    ["relative-project", FALLBACK_CHAT_PROJECT_LABEL],
  ])("derives a stable project label from captured path %j", (path, label) => {
    expect(localChatSessionProjectDisplayName(path)).toBe(label);
  });

  it("orders current project first, sorts by recency, keeps fallback last, and preserves harnesses", () => {
    const groups = groupLocalChatSessionsByProject(
      [
        makeSummary("fallback-missing", null, "2026-01-06T00:00:00Z", { harness: "codex" }),
        makeSummary("beta-newest", "/work/beta", "2026-01-05T00:00:00Z", { harness: "codex" }),
        makeSummary("alpha-old", "/work/alpha", "2026-01-02T00:00:00Z"),
        makeSummary("fallback-unknown", "/work/unknown", "2026-01-07T00:00:00Z"),
        makeSummary("alpha-new", "/work/alpha", "2026-01-04T00:00:00Z"),
      ],
      projects,
      "/work/alpha"
    );
    expect(groups.map((g) => g.label)).toEqual(["alpha", "beta", FALLBACK_CHAT_PROJECT_LABEL]);
    expect(groups.at(0)).toMatchObject({ id: "project:alpha", projectId: "project-alpha", projectPath: "/work/alpha", isCurrentProject: true, isFallback: false });
    expect(ids(groups, 0)).toEqual(["alpha-new", "alpha-old"]);
    expect(ids(groups, 2)).toEqual(["fallback-unknown", "fallback-missing"]);
    expect(groups.at(1)?.sessions.at(0)?.harness).toBe("codex");
  });

  it("includes empty saved projects on request, current project first", () => {
    const groups = groupLocalChatSessionsByProject([makeSummary("active", "/work/alpha", "2026-01-01T00:00:00Z")], projects, "/work/beta", true);
    expect(groups.map((g) => g.id)).toEqual(["project:beta", "project:alpha"]);
    expect(groups.at(0)?.sessions).toEqual([]);
  });
});

describe("local chat session history search", () => {
  it("normalizes queries and resolves display titles safely", () => {
    expect(normalizeLocalChatSessionQuery("  Fix CHAT  ")).toBe("fix chat");
    expect(normalizeLocalChatSessionQuery(" \t ")).toBe("");
    expect(normalizeLocalChatSessionQuery(null)).toBe("");
    expect(normalizeLocalChatSessionQuery(42)).toBe("");
    expect(localChatSessionDisplayTitle({ title: "  Inferred  ", label: "Fallback" })).toBe("Inferred");
    expect(localChatSessionDisplayTitle({ title: "  ", label: "  Fallback " })).toBe("Fallback");
    expect(localChatSessionDisplayTitle({ title: 42 as never, label: null as never })).toBe("New Chat");
  });

  it("returns blank-query groups unchanged and matches title-or-fallback without searching hidden labels", () => {
    const groups = groupLocalChatSessionsByProject(
      [
        makeSummary("title-match", "/work/alpha", "2026-01-03T00:00:00Z", { title: "Fix The CHAT Panel", label: "Unrelated" }),
        makeSummary("fallback-only", "/work/alpha", "2026-01-02T00:00:00Z", { title: "Visible title", label: "Hidden fallback" }),
        makeSummary("blank-title", "/work/alpha", "2026-01-01T00:00:00Z", { title: "   ", label: "Searchable Label" }),
      ],
      projects,
      "/work/alpha"
    );
    expect(filterLocalChatSessionGroups(groups, "")).toBe(groups);
    expect(filterLocalChatSessionGroups(groups, "  \t ")).toBe(groups);
    expect(ids(filterLocalChatSessionGroups(groups, "  chat "))).toEqual(["title-match"]);
    expect(filterLocalChatSessionGroups(groups, "fallback")).toEqual([]);
    expect(ids(filterLocalChatSessionGroups(groups, "label"))).toEqual(["blank-title"]);
  });

  it("removes empty groups without mutating inputs, searches past row limit, and promotes nested matches", () => {
    const groups = groupLocalChatSessionsByProject(
      [
        makeSummary("beta-match", "/work/beta", "2026-01-05T00:00:00Z", { title: "Needle beta" }),
        makeSummary("alpha-miss", "/work/alpha", "2026-01-04T00:00:00Z", { title: "Other" }),
        makeSummary("alpha-match", "/work/alpha", "2026-01-03T00:00:00Z", { title: "Needle alpha" }),
        makeSummary("fallback-miss", null, "2026-01-02T00:00:00Z", { title: "Other" }),
      ],
      projects,
      "/work/alpha"
    );
    const filtered = filterLocalChatSessionGroups(groups, "needle");
    expect(filtered.map((g) => g.id)).toEqual(["project:alpha", "project:beta"]);
    expect(ids(filtered, 0)).toEqual(["alpha-match"]);
    expect(ids(filtered, 1)).toEqual(["beta-match"]);
    expect(groups.at(0)?.sessions).toHaveLength(2);

    const eight = groupLocalChatSessionsByProject(makeRange(8, "session", "01", (i) => (i === 7 ? "Older needle" : `Recent ${String(i + 1)}`)), projects, "/work/alpha");
    expect(ids(projectLocalChatSessionGroups(filterLocalChatSessionGroups(eight, "needle")))).toEqual(["session-8"]);

    const malformed = [makeGroup("alpha", [makeSummary("bad", "/work/alpha", "2026-01-01T00:00:00Z", { title: 12 as never, label: null as never })])];
    expect(filterLocalChatSessionGroups(malformed, "nope")).toEqual([]);
    expect(ids(filterLocalChatSessionGroups(malformed, "new chat"))).toEqual(["bad"]);

    const nested = groupLocalChatSessionsByProject(
      [
        makeSummary("parent", "/work/alpha", "2026-01-01T00:00:00Z", { providerResumeId: "root" }),
        makeSummary("child", "/work/alpha", "2026-01-01T00:00:00Z", { title: "Worker needle", providerResumeId: "c1", providerParentResumeId: "root" }),
      ],
      projects,
      "/work/alpha"
    );
    expect(ids(filterLocalChatSessionGroups(nested, "needle", new Set(["c1"])))).toEqual(["parent"]);
  });
});

describe("local chat session display projection", () => {
  it.each([
    [0, 0],
    [1, 1],
    [LOCAL_CHAT_SESSION_ROW_LIMIT, LOCAL_CHAT_SESSION_ROW_LIMIT],
    [LOCAL_CHAT_SESSION_ROW_LIMIT + 1, LOCAL_CHAT_SESSION_ROW_LIMIT],
  ])("keeps %i source sessions at %i visible rows", (sourceCount, visibleCount) => {
    const sessions = makeRange(sourceCount);
    const projected = projectLocalChatSessionGroups([makeGroup("alpha", sessions)]);
    expect(projected).toHaveLength(sourceCount === 0 ? 0 : 1);
    if (sourceCount > 0) {
      expect(projected.at(0)?.sessions).toHaveLength(visibleCount);
      expect(projected.at(0)?.allSessions).toEqual(sessions);
    }
  });

  it("caps each group independently without mutating inputs", () => {
    const alphaSessions = makeRange(8, "alpha", "02");
    const groups = [makeGroup("alpha", alphaSessions), makeGroup("beta", [makeSummary("beta-1", "/work/beta", "2026-01-01T00:00:00Z")], false)];
    const projected = projectLocalChatSessionGroups(groups);
    expect(ids(projected, 0)).toEqual(alphaSessions.slice(0, LOCAL_CHAT_SESSION_ROW_LIMIT).map((s) => s.id));
    expect(ids(projected, 1)).toEqual(["beta-1"]);
    expect(groups.at(0)?.sessions).toHaveLength(8);
    expect(projected.at(0)?.allSessions).not.toBe(alphaSessions);
  });
});

describe("ticket grouping and invariants", () => {
  const row = (id: string, ticketId: string | null, ticketTitle: string | null = "Same title") =>
    makeSummary(id, "/work/alpha", "2026-01-01T00:00:00Z", { association: { ticketId, ticketTitle } });

  it("groups by ticketId independently of titles, resolves late titles, and puts ungrouped last", () => {
    const groups = groupLocalChatSessionsByTicket([row("a", "ticket-a"), row("loose", null), row("b", "ticket-b"), row("a2", "ticket-a")]);
    expect(groups.map((g) => [g.id, g.sessions.map((s) => s.id)])).toEqual([
      ["ticket:ticket-a", ["a", "a2"]],
      ["ticket:ticket-b", ["b"]],
      ["ungrouped", ["loose"]],
    ]);
    expect(groups.at(0)?.label).toBe(groups.at(1)?.label);
    expect(groupLocalChatSessionsByTicket([row("a", "ticket-a", null)]).at(0)?.label).toBe("ticket-a");
    expect(groupLocalChatSessionsByTicket([row("a", "ticket-a", null), row("b", "ticket-a", "Resolved")]).at(0)?.label).toBe("Resolved");
  });

  const variants = [
    { ticketId: null, association: null },
    { ticketId: null, association: [] },
    { ticketId: null, association: { ticketId: 7 } },
    { ticketId: null, association: { ticketId: "  " } },
    { ticketId: "ticket-a", association: { ticketId: "ticket-a", ticketTitle: "Shared" } },
    { ticketId: "ticket-b", association: { ticketId: "ticket-b", ticketTitle: "Shared" } },
    { ticketId: "ticket-a", association: { ticketId: "ticket-a", ticketTitle: null } },
    { ticketId: "ungrouped", association: { ticketId: "ungrouped", ticketTitle: "長い" } },
  ];

  it.each([0, 1, 2, 3])("preserves partition invariants across generated %i-row histories", (length) => {
    const partition = (items: ReturnType<typeof groupLocalChatSessionsByTicket>) =>
      items.map((g) => ({ ticketId: g.ticketId, sessionIds: g.sessions.map((r) => r.id) }));

    for (let encoded = 0; encoded < variants.length ** length; encoded += 1) {
      let rem = encoded;
      const selected = Array.from({ length }, () => {
        const v = variants.at(rem % variants.length);
        rem = Math.floor(rem / variants.length);
        return v;
      });
      const rows = selected.map((v, i) => makeSummary(`s-${String(i)}`, "/work/alpha", "2026-01-01T00:00:00Z", { association: v?.association ?? null }));
      const before = structuredClone(rows);
      for (const r of rows) {
        if (r.association && typeof r.association === "object") Object.freeze(r.association);
        Object.freeze(r);
      }
      Object.freeze(rows);

      const groups = groupLocalChatSessionsByTicket(rows);
      expect(groups.flatMap((g) => g.sessions).map((r) => r.id).sort()).toEqual(rows.map((r) => r.id).sort());
      expect(new Set(groups.map((g) => g.ticketId)).size).toBe(groups.length);
      expect(rows).toEqual(before);
      const expectedTickets = [...new Set(selected.map((v) => v?.ticketId ?? null).filter((id): id is string => id !== null))];
      expect(groups.filter((g) => g.ticketId !== null).map((g) => g.ticketId)).toEqual(expectedTickets);
      const renamed = rows.map((r, i) => {
        const ticketId = selected.at(i)?.ticketId ?? null;
        return { ...r, association: ticketId ? { ticketId, ticketTitle: `R${String(i)}` } : (r.association ?? null) };
      });
      expect(partition(groupLocalChatSessionsByTicket(renamed))).toEqual(partition(groups));
    }
  });
});
