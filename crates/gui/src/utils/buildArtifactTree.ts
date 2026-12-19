import type { Artifact } from "../bindings";

export interface ArtifactTreeLeaf {
  kind: "artifact";
  id: string;
  label: string;
  displayName: string;
  artifact: Artifact;
}

export interface ArtifactTreeFolder {
  kind: "folder";
  id: string;
  path: string;
  label: string;
  children: ArtifactTreeNode[];
}

export type ArtifactTreeNode = ArtifactTreeFolder | ArtifactTreeLeaf;

interface MutableChildren {
  folders: Map<string, MutableFolder>;
  leaves: ArtifactTreeLeaf[];
}

interface MutableFolder extends MutableChildren {
  path: string;
  label: string;
}

export const artifactDisplayName = (artifact: Artifact): string => artifact.logical_name ?? artifact.filename;

export const artifactPathSegments = (displayName: string): string[] =>
  displayName.split(/[\\/]+/).filter((s) => s.length > 0);

const compareLabels = (a: string, b: string): number => (a < b ? -1 : a > b ? 1 : 0);

function compareNodes(left: ArtifactTreeNode, right: ArtifactTreeNode): number {
  if (left.kind !== right.kind) return left.kind === "folder" ? -1 : 1;
  const labelOrder = compareLabels(left.label, right.label);
  if (labelOrder !== 0) return labelOrder;
  return left.kind === "artifact" && right.kind === "artifact"
    ? compareLabels(left.id, right.id)
    : left.kind === "folder" && right.kind === "folder"
      ? compareLabels(left.path, right.path)
      : 0;
}

function sortedNodes(children: MutableChildren): ArtifactTreeNode[] {
  const folders: ArtifactTreeFolder[] = [...children.folders.values()].map((f) => ({
    kind: "folder",
    id: `folder:${f.path}`,
    path: f.path,
    label: f.label,
    children: sortedNodes(f),
  }));
  return [...folders, ...children.leaves].sort(compareNodes);
}

export function buildArtifactTree(artifacts: Artifact[]): ArtifactTreeNode[] {
  const root: MutableChildren = { folders: new Map(), leaves: [] };
  for (const artifact of artifacts) {
    const displayName = artifactDisplayName(artifact);
    const segments = artifactPathSegments(displayName);
    const leaf: ArtifactTreeLeaf = {
      kind: "artifact",
      id: artifact.id,
      label: segments.at(-1) ?? displayName,
      displayName,
      artifact,
    };
    let parent = root;
    const prefix: string[] = [];
    for (const segment of segments.slice(0, -1)) {
      prefix.push(segment);
      const path = prefix.join("/");
      let folder = parent.folders.get(path);
      if (!folder) {
        folder = { path, label: segment, folders: new Map(), leaves: [] };
        parent.folders.set(path, folder);
      }
      parent = folder;
    }
    parent.leaves.push(leaf);
  }
  return sortedNodes(root);
}

export const collectArtifactFolderIds = (nodes: ArtifactTreeNode[]): string[] =>
  nodes.flatMap((n) => (n.kind === "folder" ? [n.id, ...collectArtifactFolderIds(n.children)] : []));

export function flattenVisibleArtifactLeaves(
  nodes: ArtifactTreeNode[],
  expandedNodeIds: ReadonlySet<string>
): ArtifactTreeLeaf[] {
  return nodes.flatMap((node) =>
    node.kind === "artifact"
      ? [node]
      : expandedNodeIds.has(node.id)
        ? flattenVisibleArtifactLeaves(node.children, expandedNodeIds)
        : []
  );
}
