import { useMemo, useState } from "react";
import type { PipelineSummary, PipelineWorkflow } from "../../bindings";
import type { FactoryFilterValue } from "../../utils/workflowFactory";
import { Dropdown } from "../molecules/Dropdown";
import { kindFor } from "./adapter/buildAtlasModel";
import { buildFactoryGroups, factoryScopeKey, type FactoryGroup } from "./factoryGroups";
import { KindLegend } from "./KindLegend";
import { KINDS } from "./stepKinds";
import { StepStrip } from "./StepStrip";
import "./FactoriesPage.css";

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
  handoffs: string[];
}

interface FactoryCard {
  group: FactoryGroup;
  rows: WorkflowRow[];
  feeds: FactoryGroup[];
  fedBy: FactoryGroup[];
}

const plural = (count: number, one: string, many = `${one}s`) => `${String(count)} ${count === 1 ? one : many}`;
const workflowName = (wf: PipelineWorkflow) => wf.name || "Unnamed workflow";

function buildCards(summary: PipelineSummary): FactoryCard[] {
  const byId = new Map(summary.workflows.map((w) => [w.id, w]));
  const groups = buildFactoryGroups(summary);
  const groupOf = new Map<string, FactoryGroup>();
  for (const g of groups) for (const id of g.workflowIds) groupOf.set(id, g);
  const feeds = new Map(groups.map((g) => [g, new Set<FactoryGroup>()]));
  const fedBy = new Map(groups.map((g) => [g, new Set<FactoryGroup>()]));

  return groups.map((group) => {
    const rows = group.workflowIds.flatMap((id) => {
      const workflow = byId.get(id);
      if (!workflow) return [];
      const handoffs = new Set<string>();
      for (const tr of workflow.transitions) {
        const target = byId.get(tr.to_workflow_id);
        if (!target || target.id === workflow.id) continue;
        handoffs.add(workflowName(target));
        const tg = groupOf.get(target.id);
        if (tg && tg !== group) { feeds.get(group)?.add(tg); fedBy.get(tg)?.add(group); }
      }
      return [{ workflow, handoffs: [...handoffs] }];
    });
    return { group, rows, feeds: [...(feeds.get(group) ?? [])], fedBy: [...(fedBy.get(group) ?? [])] };
  });
}

function filterCards(cards: FactoryCard[], query: string): FactoryCard[] {
  if (!query) return cards;
  return cards.flatMap((card) => {
    if (card.group.name.toLowerCase().includes(query)) return [card];
    const rows = card.rows.filter((r) => workflowName(r.workflow).toLowerCase().includes(query));
    return rows.length ? [{ ...card, rows }] : [];
  });
}

function FactoryLinks({
  feeds, fedBy, onOpenFactory,
}: Pick<FactoryCard, "feeds" | "fedBy"> & { onOpenFactory: (scope: FactoryFilterValue) => void }) {
  if (feeds.length === 0 && fedBy.length === 0) return null;
  const renderList = (label: string, groups: FactoryGroup[]) =>
    groups.length > 0 && (
      <span>
        {label}{" "}
        {groups.map((g, i) => (
          <span key={g.name}>
            {i > 0 && ", "}
            <button type="button" className="uv-factories-link" onClick={() => { onOpenFactory(g.scope); }}>{g.name}</button>
          </span>
        ))}
      </span>
    );
  return <p className="uv-factories-links">{renderList("Feeds", feeds)}{renderList("Fed by", fedBy)}</p>;
}

function FactoryCardItem({
  card, recent, open, normalizedQuery, onOpenFactory, onOpenWorkflow, onToggle,
}: {
  card: FactoryCard;
  recent: boolean;
  open: boolean;
  normalizedQuery: string;
  onOpenFactory: (scope: FactoryFilterValue) => void;
  onOpenWorkflow: (workflowId: string) => void;
  onToggle: () => void;
}) {
  const { group, rows, feeds, fedBy } = card;
  const shown = open ? rows : rows.slice(0, ROW_CAP);
  const hidden = rows.length - shown.length;
  return (
    <li className={"uv-factories-card" + (recent ? " is-recent" : "")} data-testid={`factory-card-${group.name}`}>
      <button type="button" className="uv-factories-open" onClick={() => { onOpenFactory(group.scope); }}>
        <span className="uv-factories-name">
          {group.name}
          {recent && <span className="factory-index-recent">last opened</span>}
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
            <button type="button" className="uv-factories-wf" onClick={() => { onOpenWorkflow(workflow.id); }}>
              {workflowName(workflow)}
            </button>
            <StepStrip workflow={workflow} />
            {handoffs.length > 0 ? (
              <span className="uv-factories-handoffs" role="img" aria-label={`Hands off to ${handoffs.join(", ")}`} title={`Hands off to:\n${handoffs.join("\n")}`}>
                → {handoffs.length}
              </span>
            ) : <span />}
          </li>
        ))}
      </ul>
      {!normalizedQuery && rows.length > ROW_CAP && (
        <button type="button" className="uv-factories-more" aria-expanded={hidden === 0} onClick={onToggle}>
          {hidden > 0 ? `Show all ${plural(rows.length, "workflow")}` : "Show fewer"}
        </button>
      )}
      <FactoryLinks feeds={feeds} fedBy={fedBy} onOpenFactory={onOpenFactory} />
    </li>
  );
}

export function FactoriesPage({ summary, query, recentFactory, onOpenFactory, onOpenWorkflow }: FactoriesPageProps) {
  const cards = useMemo(() => buildCards(summary), [summary]);
  const normalizedQuery = query.trim().toLowerCase();
  const visible = useMemo(() => filterCards(cards, normalizedQuery), [cards, normalizedQuery]);
  const presentKinds = useMemo(() => {
    const kinds = new Set(summary.workflows.flatMap((w) => w.workflow_steps.map(kindFor)));
    return KINDS.filter((k) => kinds.has(k));
  }, [summary]);
  const [expanded, setExpanded] = useState<ReadonlySet<string>>(new Set());
  const toggleExpanded = (name: string) => {
    setExpanded((c) => { const n = new Set(c); if (!n.delete(name)) n.add(name); return n; });
  };
  const recentKey = factoryScopeKey(recentFactory);
  const totals = cards.reduce((s, { group }) => ({ items: s.items + group.workItemCount, active: s.active + group.activeCount }), { items: 0, active: 0 });
  const workflowOptions = useMemo(() => summary.workflows.map((wf) => ({ value: wf.id, label: workflowName(wf) })), [summary]);

  if (summary.workflows.length === 0) return <div className="uv-empty">No workflows configured</div>;

  return (
    <section className="uv-factories" aria-label="Workflow factories" data-testid="factories-page" data-no-pan>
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
            aria-label="Starting workflow" searchPlaceholder="Search workflows…" value=""
            options={[{ value: "", label: "Choose a workflow" }, ...workflowOptions]}
            onChange={(id) => { if (id) onOpenWorkflow(id); }}
          />
        </div>
      </div>
      {visible.length === 0 ? (
        <p className="uv-factories-empty" role="status">No factories or workflows match <q>{query.trim()}</q></p>
      ) : (
        <ul className="uv-factories-grid">
          {visible.map((card) => {
            const key = factoryScopeKey(card.group.scope);
            return (
              <FactoryCardItem
                key={key} card={card} recent={key !== null && key === recentKey}
                open={normalizedQuery !== "" || expanded.has(card.group.name)}
                normalizedQuery={normalizedQuery} onOpenFactory={onOpenFactory}
                onOpenWorkflow={onOpenWorkflow} onToggle={() => { toggleExpanded(card.group.name); }}
              />
            );
          })}
        </ul>
      )}
    </section>
  );
}
