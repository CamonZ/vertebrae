import { useUIStore } from "../../stores/uiStore";
import { openProjectById } from "../ProjectSwitcher/projectActivation";
import {
  Children,
  createContext,
  useContext,
  type KeyboardEvent,
  type MouseEvent,
  type ReactNode,
} from "react";
import { ArtifactEntityEmbed } from "./ArtifactEntityEmbed";
import { useInRouterContext, useNavigate } from "react-router-dom";
import {
  projectTargetKey,
  type ProjectTarget,
} from "../../query/projectTarget";
import { ClipboardIconButton } from "./ClipboardIconButton";
import { resolveEntityId } from "./EntityId";
import { LevelMark } from "./LevelMark";
import type { VtbEntityTarget } from "./vtbEntityLinkTarget";
import { useVtbEntityTarget } from "./vtbEntityScope";
import { useCachedTaskKey } from "../../hooks/useCachedTaskKey";
import { useProjectQueryTarget } from "../../query/projectTarget";

const EntityCopyContext = createContext(false);

/** Enable ID copying only within chat's rendered references. */
export function VtbEntityCopyProvider({ children }: { children: ReactNode }) {
  return (
    <EntityCopyContext.Provider value={true}>
      {children}
    </EntityCopyContext.Provider>
  );
}

interface VtbEntityLinkProps {
  target: VtbEntityTarget;
  children: ReactNode;
  onOpen: (target: VtbEntityTarget) => void;
}

function typeLabel(type: VtbEntityTarget["type"]): string {
  return type.charAt(0).toUpperCase() + type.slice(1);
}

function hasRenderableChildren(children: ReactNode): boolean {
  return Children.toArray(children).some((child) => {
    if (child == null || typeof child === "boolean") return false;
    if (typeof child === "string") return child.trim().length > 0;
    return true;
  });
}

const TASK_ENTITY_TYPES = new Set<VtbEntityTarget["type"]>([
  "task",
  "epic",
  "ticket",
]);
const COPYABLE_ENTITY_TYPES = new Set<VtbEntityTarget["type"]>([
  "task",
  "epic",
  "ticket",
  "workflow",
  "step",
  "artifact",
]);

function copyActionLabel(type: VtbEntityTarget["type"], isKey: boolean): string {
  return isKey ? `Copy ${type} key` : `Copy full ${type} ID`;
}

export function VtbEntityLink({
  target,
  children,
  onOpen,
}: VtbEntityLinkProps) {
  const copyEnabled = useContext(EntityCopyContext);
  const { scope } = useProjectQueryTarget(useVtbEntityTarget());
  const isTaskEntity = TASK_ENTITY_TYPES.has(target.type);
  const cachedTaskKey = useCachedTaskKey(
    isTaskEntity ? target.id : null,
    scope
  );
  const resolved = resolveEntityId(target.id, {
    taskKey: cachedTaskKey,
    kind: isTaskEntity ? "task" : "workflow",
  });
  const copyable = copyEnabled && COPYABLE_ENTITY_TYPES.has(target.type);
  const label = typeLabel(target.type);
  const hasLabel = hasRenderableChildren(children);

  const handleClick = (event: MouseEvent<HTMLAnchorElement>) => {
    if (
      event.defaultPrevented ||
      event.button !== 0 ||
      event.metaKey ||
      event.altKey ||
      event.ctrlKey ||
      event.shiftKey
    ) {
      return;
    }

    event.preventDefault();
    event.stopPropagation();
    onOpen(target);
  };

  const handleKeyDown = (event: KeyboardEvent<HTMLAnchorElement>) => {
    if (event.key === " ") {
      event.preventDefault();
      event.stopPropagation();
      onOpen(target);
    }
  };

  const link = (
    <a
      href={target.route}
      title={`Open ${label}`}
      aria-label={`Open ${target.type} ${target.id}`}
      data-testid="vtb-entity-link"
      data-actionable-reference="entity"
      data-vtb-entity-type={target.type}
      data-vtb-entity-id={target.id}
      data-full-id={target.id}
      data-vtb-route={target.route}
      onClick={handleClick}
      onKeyDown={handleKeyDown}
      className="inline-flex cursor-pointer items-center gap-1 rounded-[var(--radius-md)] align-baseline text-[var(--link-fg)] underline decoration-current/30 outline-none hover:decoration-current"
    >
      {target.level && (
        <LevelMark
          level={target.level}
          className="pointer-events-none h-3.5 w-3.5"
          testId="vtb-entity-level-mark"
        />
      )}
      <span className="pointer-events-none text-[0.95em] leading-none">
        {hasLabel ? children : label}
      </span>
    </a>
  );

  return copyable ? (
    <span className="inline-flex items-center gap-1 align-baseline">
      {link}
      <ClipboardIconButton
        text={resolved.copyValue ?? target.id}
        label={copyActionLabel(target.type, resolved.isKey)}
        className="inline-flex h-4 w-4 cursor-pointer items-center justify-center rounded-[var(--radius-md)] text-fg-mute hover:bg-bg-hover hover:text-fg"
        iconSize="h-3 w-3"
        tooltipPlacement="top"
      />
    </span>
  ) : (
    link
  );
}

function openTarget(
  target: VtbEntityTarget,
  projectTarget: ProjectTarget,
  goTo: (route: string) => void
) {
  const store = useUIStore.getState();

  switch (target.type) {
    case "epic":
    case "ticket":
    case "task":
      store.openTask(target.id, projectTarget);
      return;
    case "workflow":
      store.openWorkflow(target.id, projectTarget);
      return;
    case "step":
      store.openStep(target.id, null, projectTarget);
      return;
    case "artifact":
      store.openArtifact(target.id, projectTarget);
      return;
    case "project":
      void openProjectById(target.id).then((opened) => {
        if (opened) goTo(target.route);
      });
  }
}

function BrowserVtbEntityLink({
  target,
  projectTarget,
  children,
}: Omit<VtbEntityLinkProps, "onOpen"> & { projectTarget: ProjectTarget }) {
  return (
    <VtbEntityLink
      target={target}
      onOpen={(opened) => {
        openTarget(opened, projectTarget, (route) => {
          window.location.href = route;
        });
      }}
    >
      {children}
    </VtbEntityLink>
  );
}

function RoutedVtbEntityLink({
  target,
  projectTarget,
  children,
}: Omit<VtbEntityLinkProps, "onOpen"> & { projectTarget: ProjectTarget }) {
  const navigate = useNavigate();

  return (
    <VtbEntityLink
      target={target}
      onOpen={(opened) => {
        openTarget(opened, projectTarget, (route) => {
          void navigate(route);
        });
      }}
    >
      {children}
    </VtbEntityLink>
  );
}

export function VtbEntityMarkdownLink({
  target,
  children,
}: Omit<VtbEntityLinkProps, "onOpen">) {
  const routed = useInRouterContext();
  const projectTarget = useVtbEntityTarget();
  const link = routed ? (
    <RoutedVtbEntityLink target={target} projectTarget={projectTarget}>
      {children}
    </RoutedVtbEntityLink>
  ) : (
    <BrowserVtbEntityLink target={target} projectTarget={projectTarget}>
      {children}
    </BrowserVtbEntityLink>
  );

  const content =
    target.type === "artifact" ? (
      <ArtifactEntityEmbed id={target.id}>{link}</ArtifactEntityEmbed>
    ) : (
      link
    );

  if (projectTarget.kind === "selected") return content;

  return (
    <span data-vtb-entity-scope={projectTargetKey(projectTarget)}>
      {content}
    </span>
  );
}
