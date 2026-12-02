import { useMemo, useState } from "react";
import type { PipelineSummary, PipelineWorkflow } from "../../bindings";
import type { FactoryFilterValue } from "../../utils/workflowFactory";
import { Dropdown } from "../molecules/Dropdown";
import { kindFor } from "./adapter/buildAtlasModel";
import { KindLegend } from "./KindLegend";
import { KINDS } from "./stepKinds";
import { StepStrip } from "./StepStrip";
import {
  buildFactoryGroups,
  factoryScopeKey,
  type FactoryGroup,
} from "./factoryGroups";
import "./FactoriesPage.css";

/** Workflow rows a collapsed card lists before "Show all". */
const ROW_CAP = 6;

interface FactoriesPageProps {
  summary: PipelineSummary;
  query: string;
  recentFactory: FactoryFilterValue;
  onOpenFactory: (scope: FactoryFilterValue) => void;
  onOpenWorkflow: (workflowId: string) => void;
}

interface WorkflowRow {
  workflow: PipelineWorkflow;
  /** Workflows this one hands work to, deduplicated, in transition order. */
  handoffs: string[];
}

interface FactoryCard {
  group: FactoryGroup;
  rows: WorkflowRow[];
  /** Other factories this factory hands work to, and receives work from. */
  feeds: FactoryGroup[];
  fedBy: FactoryGroup[];
}

const plural = (count: number, one: string, many = `${one}s`) =>
  `${count} ${count === 1 ? one : many}`;

const workflowName = (workflow: PipelineWorkflow) =>
  workflow.name || "Unnamed workflow";

/**
 * One card per factory. A row's handoffs name target workflows; links that
 * leave the factory are also summarised once per card as feeds / fed by.
 */
function buildCards(summary: PipelineSummary): FactoryCard[] {
  const byId = new Map(summary.workflows.map((w) => [w.id, w]));
  const groups = buildFactoryGroups(summary);
  const groupOf = new Map<string, FactoryGroup>();
  for (const group of groups) {
    for (const id of group.workflowIds) groupOf.set(id, group);
  }
  const feeds = new Map(groups.map((g) => [g, new Set<FactoryGroup>()]));
  const fedBy = new Map(groups.map((g) => [g, new Set<FactoryGroup>()]));
  const rowsOf = new Map(
    groups.map((group) => [
      group,
      group.workflowIds.flatMap((id) => {
        const workflow = byId.get(id);
        if (!workflow) return [];
        const handoffs = new Set<string>();
        for (const transition of workflow.transitions) {
          const target = byId.get(transition.to_workflow_id);
          if (!target || target.id === workflow.id) continue;
          handoffs.add(workflowName(target));
          const targetGroup = groupOf.get(target.id);
          if (targetGroup && targetGroup !== group) {
            feeds.get(group)!.add(targetGroup);
            fedBy.get(targetGroup)!.add(group);
          }
        }
        return [{ workflow, handoffs: [...handoffs] }];
      }),
    ])
  );
  return groups.map((group) => ({
    group,
    rows: rowsOf.get(group)!,
    feeds: [...feeds.get(group)!],
    fedBy: [...fedBy.get(group)!],
  }));
}

/** Factory-name matches keep the whole card; otherwise only matching workflows. */
function filterCards(cards: FactoryCard[], query: string): FactoryCard[] {
  if (!query) return cards;
  return cards.flatMap((card) => {
    if (card.group.name.toLowerCase().includes(query)) return [card];
    const rows = card.rows.filter((row) =>
      workflowName(row.workflow).toLowerCase().includes(query)
    );
    return rows.length ? [{ ...card, rows }] : [];
  });
}

/** "Feeds X · Fed by Y": each factory name opens that factory. */
function FactoryLinks({
  feeds,
  fedBy,
  onOpenFactory,
}: Pick<FactoryCard, "feeds" | "fedBy"> & {
  onOpenFactory: (scope: FactoryFilterValue) => void;
}) {
  const links = (label: string, groups: FactoryGroup[]) =>
    groups.length > 0 && (
      <span>
        {label}{" "}
        {groups.map((group, index) => (
          <span key={group.name}>
            {index > 0 && ", "}
            <button
              type="button"
              className="uv-factories-link"
              onClick={() => onOpenFactory(group.scope)}
            >
              {group.name}
            </button>
          </span>
        ))}
      </span>
    );
  if (feeds.length === 0 && fedBy.length === 0) return null;
  return (
    <p className="uv-factories-links">
      {links("Feeds", feeds)}
      {links("Fed by", fedBy)}
    </p>
  );
}

/**
 * The Atlas root: one card per factory, each listing its workflows with their
 * step-type strip and where their work goes next. Opening a factory lays out
 * its canvas; opening a workflow lays out that workflow alone. Nothing here is
 * laid out, so the root costs no layout work.
 */
export function FactoriesPage({
  summary,
  query,
  recentFactory,
  onOpenFactory,
  onOpenWorkflow,
}: FactoriesPageProps) {
  const cards = useMemo(() => buildCards(summary), [summary]);
  const normalizedQuery = query.trim().toLowerCase();
  const visible = useMemo(
    () => filterCards(cards, normalizedQuery),
    [cards, normalizedQuery]
  );
  const presentKinds = useMemo(() => {
    const kinds = new Set(
      summary.workflows.flatMap((w) => w.workflow_steps.map(kindFor))
    );
    return KINDS.filter((kind) => kinds.has(kind));
  }, [summary]);
  const [expanded, setExpanded] = useState<ReadonlySet<string>>(new Set());
  const toggleExpanded = (name: string) =>
    setExpanded((current) => {
      const next = new Set(current);
      if (!next.delete(name)) next.add(name);
      return next;
    });
  const recentKey = factoryScopeKey(recentFactory);
  const totals = cards.reduce(
    (sum, { group }) => ({
      items: sum.items + group.workItemCount,
      active: sum.active + group.activeCount,
    }),
    { items: 0, active: 0 }
  );
  const workflowOptions = useMemo(
    () =>
      summary.workflows.map((workflow) => ({
        value: workflow.id,
        label: workflowName(workflow),
      })),
    [summary]
  );

  if (summary.workflows.length === 0) {
    return <div className="uv-empty">No workflows configured</div>;
  }

  return (
    <section
      className="uv-factories"
      aria-label="Workflow factories"
      data-testid="factories-page"
      data-no-pan
    >
      <div className="uv-factories-band">
        <div className="uv-factories-overview">
          <p className="uv-factories-totals">
            <span>{plural(cards.length, "factory", "factories")}</span>
            <span>{plural(summary.workflows.length, "workflow")}</span>
            <span>{plural(totals.items, "item")}</span>
            <span>{totals.active} active</span>
          </p>
          <KindLegend kinds={presentKinds} inline />
        </div>
        <div className="uv-factories-start">
          <span>Start from one workflow</span>
          <Dropdown
            aria-label="Starting workflow"
            searchPlaceholder="Search workflows…"
            value=""
            options={[
              { value: "", label: "Choose a workflow" },
              ...workflowOptions,
            ]}
            onChange={(id) => id && onOpenWorkflow(id)}
          />
        </div>
      </div>

      {visible.length === 0 ? (
        <p className="uv-factories-empty" role="status">
          No factories or workflows match <q>{query.trim()}</q>
        </p>
      ) : (
        <ul className="uv-factories-grid">
          {visible.map(({ group, rows, feeds, fedBy }) => {
            const key = factoryScopeKey(group.scope);
            const recent = key !== null && key === recentKey;
            // A search shows every match; otherwise long cards collapse.
            const open = normalizedQuery !== "" || expanded.has(group.name);
            const shown = open ? rows : rows.slice(0, ROW_CAP);
            const hidden = rows.length - shown.length;
            return (
              <li
                key={key}
                className={"uv-factories-card" + (recent ? " is-recent" : "")}
                data-testid={`factory-card-${group.name}`}
              >
                <button
                  type="button"
                  className="uv-factories-open"
                  onClick={() => onOpenFactory(group.scope)}
                >
                  <span className="uv-factories-name">
                    {group.name}
                    {recent && (
                      <span className="factory-index-recent">last opened</span>
                    )}
                  </span>
                  <span className="uv-factories-meta">
                    <span>{plural(group.workflowCount, "workflow")}</span>
                    <span>{plural(group.workItemCount, "item")}</span>
                    <span>{group.activeCount} active</span>
                  </span>
                </button>
                <ul className="uv-factories-workflows">
                  {shown.map(({ workflow, handoffs }) => (
                    <li key={workflow.id}>
                      <button
                        type="button"
                        className="uv-factories-wf"
                        onClick={() => onOpenWorkflow(workflow.id)}
                      >
                        {workflowName(workflow)}
                      </button>
                      <StepStrip workflow={workflow} />
                      {handoffs.length > 0 ? (
                        <span
                          className="uv-factories-handoffs"
                          role="img"
                          aria-label={`Hands off to ${handoffs.join(", ")}`}
                          title={`Hands off to:\n${handoffs.join("\n")}`}
                        >
                          → {handoffs.length}
                        </span>
                      ) : (
                        <span />
                      )}
                    </li>
                  ))}
                </ul>
                {!normalizedQuery && rows.length > ROW_CAP && (
                  <button
                    type="button"
                    className="uv-factories-more"
                    aria-expanded={hidden === 0}
                    onClick={() => toggleExpanded(group.name)}
                  >
                    {hidden > 0
                      ? `Show all ${plural(rows.length, "workflow")}`
                      : "Show fewer"}
                  </button>
                )}
                <FactoryLinks
                  feeds={feeds}
                  fedBy={fedBy}
                  onOpenFactory={onOpenFactory}
                />
              </li>
            );
          })}
        </ul>
      )}
    </section>
  );
}
