import { Fragment, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useSearchParams } from "react-router-dom";
import type { Artifact } from "../bindings";
import { EmptyState } from "../components/molecules/EmptyState";
import { ScopeChip } from "../components/molecules/ScopeChip";
import { TreeNode } from "../components/molecules/TreeNode";
import { Spinner } from "../components/Spinner";
import { Button } from "../components/atoms/Button";
import { useExpandedNodes } from "../hooks/useExpandedNodes";
import { useProjectArtifacts } from "../hooks/useProjectArtifacts";
import { useShellHeader } from "../hooks/useShellHeader";
import { useSelectedProjectArtifactId } from "../stores/uiSelectors";
import { useUIStore } from "../stores/uiStore";
import {
  buildArtifactTree,
  collectArtifactFolderIds,
  flattenVisibleArtifactLeaves,
  type ArtifactTreeNode,
} from "../utils/buildArtifactTree";
import { formatRelative } from "../utils/formatRelative";

const UPPERCASE_FORMATS = new Set(["json", "yaml", "toml", "html", "csv", "xml"]);
const encoder = new TextEncoder();

const artifactCue = (a: Artifact) =>
  !a.metadata ? "raw" : a.metadata.content_kind === "conversation" ? "conversation" : a.metadata.format;

function artifactTypeLabel(a: Artifact): string {
  const cue = artifactCue(a);
  if (cue === "conversation") return "Conversation";
  if (cue === "raw") return "Raw";
  return UPPERCASE_FORMATS.has(cue) ? cue.toUpperCase() : cue.charAt(0).toUpperCase() + cue.slice(1);
}

function formatSize(bytes: number): string {
  if (bytes < 1024) return `${String(bytes)} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

const artifactBytes = (a: Artifact) => encoder.encode(a.body).length;
const artifactUpdated = (a: Artifact) => a.updated_at ?? a.created_at ?? null;
const folderArtifacts = (node: ArtifactTreeNode): Artifact[] =>
  node.kind === "artifact" ? [node.artifact] : node.children.flatMap(folderArtifacts);
const latest = (dates: (string | null)[]) =>
  dates.reduce<string | null>((best, d) => (d && (!best || d > best) ? d : best), null);

function sameIds(left: ReadonlySet<string>, right: ReadonlySet<string>): boolean {
  if (left.size !== right.size) return false;
  for (const id of left) if (!right.has(id)) return false;
  return true;
}

function artifactTypeCounts(artifacts: Artifact[]) {
  const counts = new Map<string, number>();
  for (const a of artifacts) {
    const label = artifactTypeLabel(a);
    counts.set(label, (counts.get(label) ?? 0) + 1);
  }
  return [...counts.entries()].sort(([l, lc], [r, rc]) => rc - lc || l.localeCompare(r));
}

function ArtifactColumns({ type, typeKind, size, updated, typeTestId }: {
  type: string; typeKind?: string; size: string; updated: string | null; typeTestId?: string;
}) {
  return (
    <span className="artifact-cols">
      <span className="artifact-col-type" data-kind={typeKind} data-testid={typeTestId}>{type}</span>
      <span className="artifact-col-size">{size}</span>
      <span className="artifact-col-when">{updated ? formatRelative(updated) : ""}</span>
    </span>
  );
}

const FileIcon = () => (
  <svg aria-hidden viewBox="0 0 24 24" className="artifact-icon" fill="none" stroke="currentColor" strokeWidth={1.8} strokeLinejoin="round">
    <path d="M6 3h8l4 4v14H6z" /><path d="M14 3v4h4" />
  </svg>
);

const FolderIcon = () => (
  <svg aria-hidden viewBox="0 0 24 24" className="artifact-icon folder" fill="none" stroke="currentColor" strokeWidth={1.8} strokeLinejoin="round">
    <path d="M3 6h6l2 2h10v11H3z" />
  </svg>
);

interface ArtifactTreeRowsProps {
  nodes: ArtifactTreeNode[]; depth: number; expandedNodeIds: ReadonlySet<string>;
  selectedArtifactId: string | null; onToggle: (id: string) => void; onSelect: (a: Artifact) => void;
}

function ArtifactTreeRows(p: ArtifactTreeRowsProps) {
  return p.nodes.map((node) => {
    if (node.kind === "artifact") {
      return (
        <TreeNode
          key={node.id} depth={p.depth} selected={node.id === p.selectedArtifactId}
          onSelect={() => { p.onSelect(node.artifact); }} icon={<FileIcon />} showGuides testId={`artifact-tree-leaf-${node.id}`}
          right={
            <ArtifactColumns
              type={artifactTypeLabel(node.artifact)} typeKind={artifactCue(node.artifact)}
              typeTestId={`artifact-tree-type-${node.id}`} size={formatSize(artifactBytes(node.artifact))}
              updated={artifactUpdated(node.artifact)}
            />
          }
        >
          {node.label}
        </TreeNode>
      );
    }
    const expanded = p.expandedNodeIds.has(node.id);
    const contents = folderArtifacts(node);
    return (
      <Fragment key={node.id}>
        <TreeNode
          depth={p.depth} hasChildren={node.children.length > 0} expanded={expanded}
          onToggle={() => { p.onToggle(node.id); }} icon={<FolderIcon />} showGuides testId={`artifact-tree-folder-${node.id}`}
          right={
            <ArtifactColumns
              type={`${String(contents.length)} item${contents.length === 1 ? "" : "s"}`}
              size={formatSize(contents.reduce((sum, item) => sum + artifactBytes(item), 0))}
              updated={latest(contents.map(artifactUpdated))}
            />
          }
        >
          {node.label}
        </TreeNode>
        {expanded && (
          <div role="group" aria-label={`Contents of ${node.label}`}>
            <ArtifactTreeRows {...p} nodes={node.children} depth={p.depth + 1} />
          </div>
        )}
      </Fragment>
    );
  });
}

function useAutoExpandFolders(projectId: string | null, folderIds: string[], expandedNodes: ReturnType<typeof useExpandedNodes>) {
  const projectRef = useRef<string | null | undefined>(undefined);
  const initializedRef = useRef(false);
  const knownRef = useRef(new Set<string>());

  useEffect(() => {
    if (projectRef.current !== projectId) {
      projectRef.current = projectId;
      initializedRef.current = false;
      knownRef.current = new Set();
    }
    const valid = new Set(folderIds);
    const next = initializedRef.current
      ? new Set([...expandedNodes.expandedNodeIds].filter((id) => valid.has(id)))
      : new Set(valid);
    if (initializedRef.current) for (const id of valid) if (!knownRef.current.has(id)) next.add(id);
    knownRef.current = valid;
    initializedRef.current = true;
    if (!sameIds(expandedNodes.expandedNodeIds, next)) expandedNodes.expandAll([...next]);
  }, [expandedNodes, folderIds, projectId]);
}

function ArtifactsTreeBody(p: {
  isLoading: boolean; error: string | null; count: number; tree: ArtifactTreeNode[];
  expandedNodeIds: ReadonlySet<string>; selectedArtifactId: string | null;
  onToggle: (id: string) => void; onSelect: (a: Artifact) => void;
}) {
  if (p.isLoading && p.count === 0) return <div className="flex justify-center py-8" aria-label="Loading artifacts"><Spinner /></div>;
  if (p.error) return <p role="alert" className="p-4 text-content text-err">{p.error}</p>;
  if (p.count === 0) return <EmptyState title="No project artifacts yet" description="Artifacts attached to this project appear here." />;
  return (
    <ArtifactTreeRows
      nodes={p.tree} depth={0} expandedNodeIds={p.expandedNodeIds}
      selectedArtifactId={p.selectedArtifactId} onToggle={p.onToggle} onSelect={p.onSelect}
    />
  );
}

export function ArtifactsPage() {
  const { artifacts: allArtifacts, isLoading, error } = useProjectArtifacts();
  const [typeFilter, setTypeFilter] = useState<string | null>(null);
  const typeCounts = useMemo(() => artifactTypeCounts(allArtifacts), [allArtifacts]);
  const activeType = typeFilter && typeCounts.some(([l]) => l === typeFilter) ? typeFilter : null;
  const artifacts = useMemo(
    () => (activeType ? allArtifacts.filter((a) => artifactTypeLabel(a) === activeType) : allArtifacts),
    [activeType, allArtifacts]
  );
  const expandedNodes = useExpandedNodes();
  const selectedArtifactId = useSelectedProjectArtifactId();
  const openArtifact = useUIStore((s) => s.openArtifact);
  const openArtifactDraft = useUIStore((s) => s.openArtifactDraft);
  const tree = useMemo(() => buildArtifactTree(artifacts), [artifacts]);
  const folderIds = useMemo(() => collectArtifactFolderIds(tree), [tree]);
  const visibleLeaves = useMemo(() => flattenVisibleArtifactLeaves(tree, expandedNodes.expandedNodeIds), [tree, expandedNodes.expandedNodeIds]);

  useAutoExpandFolders(artifacts[0]?.project_id ?? null, folderIds, expandedNodes);

  const [searchParams] = useSearchParams();
  const linkedArtifactId = searchParams.get("artifactId");
  useEffect(() => { if (linkedArtifactId) openArtifact(linkedArtifactId); }, [linkedArtifactId, openArtifact]);

  const headerActions = useMemo(() => (
    <Button size="sm" variant="primary" data-testid="artifacts-new-artifact" onClick={() => { openArtifactDraft(null); }}>
      New artifact
    </Button>
  ), [openArtifactDraft]);
  useShellHeader(headerActions);

  const onListKeyDown = useCallback((event: React.KeyboardEvent<HTMLDivElement>) => {
    if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
    event.preventDefault();
    if (visibleLeaves.length === 0) return;
    const idx = visibleLeaves.findIndex((leaf) => leaf.id === selectedArtifactId);
    const down = event.key === "ArrowDown";
    const nextIdx = idx < 0 ? (down ? 0 : visibleLeaves.length - 1) : Math.max(0, Math.min(visibleLeaves.length - 1, idx + (down ? 1 : -1)));
    const leaf = visibleLeaves.at(nextIdx);
    if (leaf) openArtifact(leaf.id);
  }, [openArtifact, selectedArtifactId, visibleLeaves]);

  return (
    <div className="tasks-v2 flex min-h-0 flex-1">
      <main className="list-col" aria-label="Project artifacts">
        <h1 className="sr-only">Artifacts</h1>
        <div className="list-head">
          <div className="scope-row" data-testid="artifacts-type-filter">
            <div className="scope-primary" role="group" aria-label="Filter artifacts by type">
              <ScopeChip active={activeType === null} {...(isLoading || error ? {} : { count: allArtifacts.length })} label="All" onClick={() => { setTypeFilter(null); }} />
              {typeCounts.map(([label, count]) => (
                <ScopeChip key={label} active={activeType === label} count={count} label={label} onClick={() => { setTypeFilter(activeType === label ? null : label); }} />
              ))}
            </div>
          </div>
          <div className="artifact-list-head" aria-hidden>
            <span>Name</span>
            <span className="artifact-cols">
              <span className="artifact-col-type">Type</span>
              <span className="artifact-col-size">Size</span>
              <span className="artifact-col-when">Updated</span>
            </span>
          </div>
        </div>
        <div role="tree" aria-label="Project artifacts" tabIndex={0} onKeyDown={onListKeyDown} className="min-h-0 flex-1 overflow-y-auto p-2">
          <ArtifactsTreeBody
            isLoading={isLoading} error={error} count={artifacts.length} tree={tree}
            expandedNodeIds={expandedNodes.expandedNodeIds} selectedArtifactId={selectedArtifactId}
            onToggle={expandedNodes.toggleNode} onSelect={(a) => { openArtifact(a.id); }}
          />
        </div>
      </main>
    </div>
  );
}
