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
  SELECTED_ENTITY_SCOPE,
  UNAVAILABLE_ENTITY_SCOPE,
  useEntityPanelStore,
  type EntityPanelScope,
} from "../../stores/entityPanelStore";
import { ClipboardIconButton } from "./ClipboardIconButton";
import { LevelMark } from "./LevelMark";
import type { VtbEntityTarget } from "./vtbEntityLinkTarget";
import {
  useVtbEntityScope,
  vtbEntityScopeKey,
  type VtbEntityScopeResolution,
} from "./vtbEntityScope";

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

export function VtbEntityLink({
  target,
  children,
  onOpen,
}: VtbEntityLinkProps) {
  const copyEnabled = useContext(EntityCopyContext);
  const copyable =
    copyEnabled &&
    (target.type === "task" ||
      target.type === "epic" ||
      target.type === "ticket" ||
      target.type === "workflow" ||
      target.type === "step" ||
      target.type === "artifact");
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
      className="inline-flex cursor-pointer items-center gap-1 rounded-sm align-baseline text-[var(--link-fg)] underline decoration-current/30 outline-none hover:decoration-current"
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
        text={target.id}
        label={`Copy full ${target.type} ID`}
        className="inline-flex h-4 w-4 cursor-pointer items-center justify-center rounded text-fg-mute hover:bg-bg-hover hover:text-fg"
        iconSize="h-3 w-3"
        tooltipPlacement="top"
      />
    </span>
  ) : (
    link
  );
}

function panelScopeFromResolution(
  resolution: VtbEntityScopeResolution
): EntityPanelScope {
  switch (resolution.kind) {
    case "inherit":
      return SELECTED_ENTITY_SCOPE;
    case "project":
      return { kind: "project", scope: resolution.scope };
    case "loading":
    case "unavailable":
      return UNAVAILABLE_ENTITY_SCOPE;
  }
}

function openTargetPanel(
  target: VtbEntityTarget,
  scope: EntityPanelScope
): boolean {
  const store = useEntityPanelStore.getState();

  switch (target.type) {
    case "epic":
    case "ticket":
    case "task":
      store.openTask(target.id, scope);
      return true;
    case "workflow":
      store.openWorkflow(target.id, scope);
      return true;
    case "step":
      store.openStep(target.id, null, scope);
      return true;
    case "artifact":
      store.openArtifact(target.id, scope);
      return true;
    case "project":
      return false;
  }
}

function BrowserVtbEntityLink({
  target,
  scope,
  children,
}: Omit<VtbEntityLinkProps, "onOpen"> & { scope: EntityPanelScope }) {
  return (
    <VtbEntityLink
      target={target}
      onOpen={(opened) => {
        if (openTargetPanel(opened, scope)) return;
        window.location.href = opened.route;
      }}
    >
      {children}
    </VtbEntityLink>
  );
}

function RoutedVtbEntityLink({
  target,
  scope,
  children,
}: Omit<VtbEntityLinkProps, "onOpen"> & { scope: EntityPanelScope }) {
  const navigate = useNavigate();

  return (
    <VtbEntityLink
      target={target}
      onOpen={(opened) => {
        if (openTargetPanel(opened, scope)) return;
        navigate(opened.route);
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
  const resolution = useVtbEntityScope();
  const scope = panelScopeFromResolution(resolution);
  const link = routed ? (
    <RoutedVtbEntityLink target={target} scope={scope}>
      {children}
    </RoutedVtbEntityLink>
  ) : (
    <BrowserVtbEntityLink target={target} scope={scope}>
      {children}
    </BrowserVtbEntityLink>
  );

  const content =
    target.type === "artifact" ? (
      <ArtifactEntityEmbed id={target.id}>{link}</ArtifactEntityEmbed>
    ) : (
      link
    );

  if (resolution.kind === "inherit") return content;

  return (
    <span data-vtb-entity-scope={vtbEntityScopeKey(resolution)}>{content}</span>
  );
}
