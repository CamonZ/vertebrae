import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type ReactElement,
  type ReactNode,
} from "react";
import { NavLink, useLocation, useNavigate } from "react-router-dom";
import { commands } from "../bindings";
import {
  cacheCurrentProject,
  useCurrentProject,
  projectAvatarBucket,
} from "../hooks/useCurrentProject";
import { selectProjectScope } from "../stores";
import { open } from "@tauri-apps/plugin-dialog";
import { Tooltip } from "./atoms/Tooltip";
import { Icon } from "./atoms/Icon";
import { useGuiUpdateStore } from "../stores/guiUpdateStore";
import { THINKING_LINES_GALLERY_PATH } from "../devRoutes";
import {
  ariaShortcut,
  destinationForShortcut,
  openDestination,
  RAIL_DESTINATIONS,
  SETTINGS_DESTINATION,
  shortcutLabel,
  type AppDestination,
  type AppDestinationId,
} from "../utils/appDestinations";
import { applyChatIntent, useChatPageShown } from "../utils/chatVisibility";

const RAIL_ITEM_CLASS = [
  "group relative flex h-7 w-7 items-center justify-center rounded-[var(--radius-md)]",
  "transition-[background-color,color] duration-[var(--t-fast)] ease-[var(--ease-default)]",
].join(" ");

function railItemClass(active: boolean) {
  return [
    RAIL_ITEM_CLASS,
    active
      ? "bg-[var(--color-accent-wash)] text-[var(--color-accent)]"
      : "text-[var(--color-fg-mute)] hover:bg-[var(--color-bg-1)] hover:text-[var(--color-fg)]",
  ].join(" ");
}

function RailItemContent({
  id,
  icon,
  active,
  withDot,
}: {
  id: string;
  icon: ReactNode;
  active: boolean;
  withDot?: boolean | undefined;
}) {
  return (
    <>
      {active && (
        <span
          aria-hidden
          className="absolute left-[-8px] top-1/2 h-5 w-0.5 -translate-y-1/2 rounded-r bg-[var(--color-accent)] shadow-[0_0_6px_var(--color-accent-glow)]"
        />
      )}
      <span className="relative shrink-0">
        {icon}
        {withDot && (
          <span
            aria-hidden
            data-testid={`sidebar-nav-${id}-badge`}
            className="absolute -right-1 -top-1 h-1.5 w-1.5 rounded-full bg-[var(--color-accent)] shadow-[0_0_4px_var(--color-accent-glow)]"
          />
        )}
      </span>
    </>
  );
}

function RailTooltip({
  label,
  shortcut,
  children,
}: {
  label: string;
  shortcut?: string | undefined;
  children: ReactElement;
}) {
  return (
    <Tooltip
      portal
      placement="right"
      label={
        <span className="flex items-center gap-2">
          {label}
          {shortcut && (
            <kbd className="font-mono text-[var(--color-fg-mute)]">
              {shortcut}
            </kbd>
          )}
        </span>
      }
    >
      {children}
    </Tooltip>
  );
}

interface RailLinkProps {
  id: string;
  label: string;
  to: string;
  icon: ReactNode;
  destination?: AppDestination;
  covered?: boolean;
  withDot?: boolean | undefined;
}

function RailLink({
  id,
  label,
  to,
  icon,
  destination,
  covered = false,
  withDot,
}: RailLinkProps) {
  return (
    <li>
      <RailTooltip
        label={label}
        shortcut={destination && shortcutLabel(destination)}
      >
        <NavLink
          to={to}
          data-testid={`sidebar-nav-${id}`}
          aria-label={label}
          aria-keyshortcuts={destination && ariaShortcut(destination)}
          aria-current={covered ? "false" : "page"}
          onClick={() => {
            applyChatIntent("show-page");
          }}
          className={({ isActive }) => railItemClass(isActive && !covered)}
        >
          {({ isActive }) => (
            <RailItemContent
              id={id}
              icon={icon}
              active={isActive && !covered}
              withDot={withDot}
            />
          )}
        </NavLink>
      </RailTooltip>
    </li>
  );
}

function RailChatButton({
  destination,
  active,
}: {
  destination: AppDestination;
  active: boolean;
}) {
  return (
    <li>
      <RailTooltip
        label={destination.label}
        shortcut={shortcutLabel(destination)}
      >
        <button
          type="button"
          data-testid={`sidebar-nav-${destination.id}`}
          aria-label={destination.label}
          aria-keyshortcuts={ariaShortcut(destination)}
          aria-current={active ? "page" : undefined}
          onClick={() => {
            applyChatIntent("show-chat");
          }}
          className={railItemClass(active)}
        >
          <RailItemContent
            id={destination.id}
            icon={RAIL_ICONS[destination.id]}
            active={active}
          />
        </button>
      </RailTooltip>
    </li>
  );
}

function RailDestination({
  destination,
  chatExpanded,
  withDot,
}: {
  destination: AppDestination;
  chatExpanded: boolean;
  withDot?: boolean | undefined;
}) {
  if (destination.kind === "chat") {
    return <RailChatButton destination={destination} active={chatExpanded} />;
  }

  return (
    <RailLink
      id={destination.id}
      label={destination.label}
      to={destination.route}
      icon={RAIL_ICONS[destination.id]}
      destination={destination}
      covered={chatExpanded}
      withDot={withDot}
    />
  );
}

/**
 * Hashed-color project avatar with name monogram. Eight palette buckets
 * derived from the project name — no user setup required.
 */
function ProjectAvatar({
  name,
  path,
  onClick,
  buttonRef,
}: {
  name: string;
  path: string;
  onClick: () => void;
  buttonRef?: React.Ref<HTMLButtonElement>;
}) {
  const bucket = projectAvatarBucket(name);
  const palette = [
    "bg-[oklch(0.62_0.15_55)]", // accent deep
    "bg-[oklch(0.55_0.15_145)]", // green
    "bg-[oklch(0.55_0.15_75)]", // amber
    "bg-[oklch(0.55_0.13_220)]", // blue
    "bg-[oklch(0.50_0.18_25)]", // red
    "bg-[oklch(0.48_0.18_285)]", // violet
    "bg-[oklch(0.50_0.15_145)]", // green deep
    "bg-[oklch(0.42_0.04_250)]", // slate
  ];
  return (
    <Tooltip label={path} placement="right" delay={400}>
      <button
        ref={buttonRef}
        type="button"
        onClick={onClick}
        aria-label={`Switch project · ${name}`}
        data-testid="sidebar-project-avatar"
        className={[
          "flex h-7 w-7 items-center justify-center rounded-[var(--radius-md)]",
          // Project monogram is part of the Hearth wordmark family — serif
          // italic (Newsreader), not the mono UI numerals. `leading-none`
          // collapses the line box so the glyph centers vertically (matching
          // the design's `.app-rail .logo`); the 0.5px right→left translate is
          // an optical nudge to counter the italic slant pushing the glyph
          // visually right.
          "font-serif text-lg italic leading-none text-white",
          "[transform:translateX(-0.5px)]",
          "ring-0 transition-shadow duration-[var(--t-fast)] hover:ring-2 hover:ring-[var(--color-accent-wash)]",
          palette[bucket],
        ].join(" ")}
      >
        {name.charAt(0).toUpperCase()}
      </button>
    </Tooltip>
  );
}

interface ProjectListEntry {
  slug: string;
  path: string;
}

type AddProjectState =
  | { status: "idle" }
  | { status: "adding"; path: string }
  | { status: "error"; path: string | null; message: string };

/**
 * Popover anchored to the project avatar. Lists known projects — clicking an
 * entry switches the active project — and offers a "+" affordance to add a new
 * project via the directory picker.
 */
function ProjectPopover({
  current,
  anchorRef,
  onClose,
  onSwitched,
  onAddProject,
  onAddProjectFailed,
  addProjectState,
  onRetryAddProject,
}: {
  current: string | null;
  /** Anchor (the project avatar) — clicks on it are ignored so it can toggle. */
  anchorRef: React.RefObject<HTMLElement | null>;
  onClose: () => void;
  /** Called after the active project changed, so the host can refresh + close. */
  onSwitched: () => void;
  /** Called with the picked directory so the host can run initialization. */
  onAddProject: (path: string) => Promise<void>;
  /** Called when the directory picker itself fails. */
  onAddProjectFailed: (message: string) => void;
  addProjectState: AddProjectState;
  onRetryAddProject: () => void;
}) {
  const ref = useRef<HTMLDivElement | null>(null);
  const pickerBusy = useRef(false);
  const [projects, setProjects] = useState<ProjectListEntry[]>([]);

  useEffect(() => {
    function onDocClick(e: MouseEvent) {
      const target = e.target as Node;
      // Ignore clicks inside the popover or on the anchor (the anchor toggles).
      if (ref.current && ref.current.contains(target)) return;
      if (anchorRef.current && anchorRef.current.contains(target)) return;
      onClose();
    }
    function onKey(e: KeyboardEvent) {
      if (e.key === "Escape") onClose();
    }
    document.addEventListener("mousedown", onDocClick);
    document.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("mousedown", onDocClick);
      document.removeEventListener("keydown", onKey);
    };
  }, [onClose, anchorRef]);

  const loadProjects = useCallback(async () => {
    try {
      const result = await commands.getProjects();
      if (result.status === "ok") {
        setProjects(result.data.map((p) => ({ slug: p.slug, path: p.path })));
      }
    } catch {
      setProjects([]);
    }
  }, []);

  useEffect(() => {
    void loadProjects();
  }, [loadProjects]);

  const [switchError, setSwitchError] = useState<string | null>(null);
  const handleSelect = useCallback(
    async (entry: ProjectListEntry) => {
      // Selecting the active project is a no-op — just close.
      if (entry.slug === current) {
        onClose();
        return;
      }
      try {
        setSwitchError(null);
        const result = await commands.setCurrentProject(entry.slug);
        if (result.status === "ok") {
          selectProjectScope(result.data);
          if (result.data.scope) cacheCurrentProject(result.data.scope, entry);
          onSwitched();
        } else setSwitchError(result.error.message);
      } catch (error) {
        setSwitchError(String(error));
      }
    },
    [current, onClose, onSwitched]
  );

  const handleAddProject = useCallback(async () => {
    if (pickerBusy.current) return;

    pickerBusy.current = true;
    try {
      const selected = await open({
        directory: true,
        multiple: false,
        title: "Select Project Directory",
      });
      if (selected && typeof selected === "string") {
        await onAddProject(selected);
      }
    } catch (error) {
      onAddProjectFailed(
        error instanceof Error ? error.message : "Failed to add project"
      );
    } finally {
      pickerBusy.current = false;
    }
  }, [onAddProject, onAddProjectFailed]);

  return (
    <div
      ref={ref}
      role="dialog"
      aria-label="Switch project"
      data-testid="sidebar-project-switcher"
      className={[
        "absolute left-12 top-14 z-50 w-[220px]",
        "rounded-[var(--radius-lg)] border border-[var(--color-line-strong)]",
        "bg-[var(--color-bg-3)] shadow-[var(--shadow-2)] py-1",
      ].join(" ")}
    >
      {switchError && (
        <p role="alert" className="px-3 py-2">
          {switchError}
        </p>
      )}
      {projects.length === 0 ? (
        <div className="px-3 py-2 text-secondary text-[var(--color-fg-mute)]">
          No recent projects
        </div>
      ) : (
        projects.map((p) => {
          const isActive = p.slug === current;
          return (
            <button
              key={p.path}
              type="button"
              onClick={() => handleSelect(p)}
              aria-current={isActive ? "true" : undefined}
              data-testid={`sidebar-project-entry-${p.slug}`}
              className={[
                "flex w-full items-center justify-between gap-2 px-3 py-2",
                "text-left text-content text-[var(--color-fg)]",
                isActive ? "cursor-default" : "hover:bg-[var(--color-bg-2)]",
              ].join(" ")}
            >
              <span className="min-w-0 truncate font-sans">{p.slug}</span>
              {isActive && (
                <span
                  aria-label="Active project"
                  className="text-[var(--color-accent)]"
                >
                  ✓
                </span>
              )}
            </button>
          );
        })
      )}
      <div className="my-1 h-px bg-[var(--color-line)]" />
      {addProjectState.status === "error" && (
        <div
          role="alert"
          data-testid="sidebar-add-project-error"
          className="space-y-2 px-3 py-2 text-secondary text-[var(--color-err)]"
        >
          <p>{addProjectState.message}</p>
          {addProjectState.path && (
            <button
              type="button"
              onClick={onRetryAddProject}
              data-testid="sidebar-add-project-retry"
              className="font-medium text-[var(--color-accent)] hover:underline"
            >
              Retry
            </button>
          )}
        </div>
      )}
      <button
        type="button"
        onClick={handleAddProject}
        disabled={addProjectState.status === "adding"}
        aria-label="Add a project"
        data-testid="sidebar-add-project"
        className="flex w-full items-center gap-2 px-3 py-2 text-left text-content text-[var(--color-fg)] hover:bg-[var(--color-bg-2)] disabled:cursor-wait disabled:opacity-60"
      >
        <span
          aria-hidden
          className="flex h-5 w-5 shrink-0 items-center justify-center rounded-[var(--radius-sm)] border border-[var(--color-line-strong)] text-[var(--color-fg-mute)]"
        >
          +
        </span>
        {addProjectState.status === "adding"
          ? "Adding project…"
          : "Add project…"}
      </button>
    </div>
  );
}

const RAIL_ICONS: Record<AppDestinationId, ReactNode> = {
  tasks: (
    <Icon size="sm" strokeWidth={2}>
      <line x1="8" y1="6" x2="21" y2="6" />
      <line x1="8" y1="12" x2="21" y2="12" />
      <line x1="8" y1="18" x2="21" y2="18" />
      {/* Round caps are required for zero-length dot lines to render. */}
      <line x1="3" y1="6" x2="3.01" y2="6" />
      <line x1="3" y1="12" x2="3.01" y2="12" />
      <line x1="3" y1="18" x2="3.01" y2="18" />
    </Icon>
  ),
  artifacts: (
    <Icon size="sm" strokeWidth={2}>
      <path d="M4 4h10l6 6v10H4z" />
      <path d="M14 4v6h6" />
    </Icon>
  ),
  daemons: (
    <Icon size="sm" strokeWidth={2}>
      <rect x="4" y="4" width="16" height="16" rx="2" />
      <path d="M8 9h8M8 13h8M8 17h4" />
      <path d="M12 1v3M12 20v3M1 12h3M20 12h3" />
    </Icon>
  ),
  design: (
    <Icon size="sm" strokeWidth={2}>
      <circle cx="5" cy="6" r="3" />
      <circle cx="19" cy="6" r="3" />
      <circle cx="12" cy="18" r="3" />
      <path d="m7 8 4 8M17 8l-4 8" />
    </Icon>
  ),
  chat: (
    <Icon size="sm" strokeWidth={2}>
      <path d="M20 11.5a7.5 7.5 0 0 1-7.5 7.5H5l1.7-3.4A7.5 7.5 0 1 1 20 11.5Z" />
    </Icon>
  ),
  settings: (
    <Icon size="sm" strokeWidth={2}>
      <path d="M12.22 2h-.44a2 2 0 0 0-2 2v.18a2 2 0 0 1-1 1.73l-.43.25a2 2 0 0 1-2 0L6.2 6.08a2 2 0 0 0-2.73.73l-.22.38a2 2 0 0 0 .73 2.73l.15.09a2 2 0 0 1 1 1.74v.5a2 2 0 0 1-1 1.74l-.15.09a2 2 0 0 0-.73 2.73l.22.38a2 2 0 0 0 2.73.73l.15-.08a2 2 0 0 1 2 0l.43.25a2 2 0 0 1 1 1.73V20a2 2 0 0 0 2 2h.44a2 2 0 0 0 2-2v-.18a2 2 0 0 1 1-1.73l.43-.25a2 2 0 0 1 2 0l.15.08a2 2 0 0 0 2.73-.73l.22-.38a2 2 0 0 0-.73-2.73l-.15-.09a2 2 0 0 1-1-1.74v-.5a2 2 0 0 1 1-1.74l.15-.09a2 2 0 0 0 .73-2.73l-.22-.38a2 2 0 0 0-2.73-.73l-.15.08a2 2 0 0 1-2 0l-.43-.25a2 2 0 0 1-1-1.73V4a2 2 0 0 0-2-2z" />
      <circle cx="12" cy="12" r="3" />
    </Icon>
  ),
};

/** Review gallery of the thinking-line shaders (shown with ⌃⌥⌘⇧G). */
const THINKING_LINES_GALLERY_NAV_ITEM = {
  id: "gallery-thinking-lines",
  to: THINKING_LINES_GALLERY_PATH,
  label: "Thinking lines gallery",
  icon: (
    <Icon size="sm" strokeWidth={2}>
      <path d="M2 12h3l2-6 4 12 3-9 2 3h6" />
    </Icon>
  ),
} as const;

/**
 * Application sidebar. 48px fixed width, icon-only nav, project avatar at top,
 * project chat and Settings pinned to the bottom.
 */
export function Sidebar() {
  const location = useLocation();
  const project = useCurrentProject();
  const navigate = useNavigate();
  const hasAvailableGuiUpdate = useGuiUpdateStore(
    (state) => state.available !== null || state.localBackend.update !== null
  );
  const chatExpanded = useChatPageShown();
  const previousPathname = useRef(location.pathname);
  const [switcherOpen, setSwitcherOpen] = useState(false);
  const [galleriesVisible, setGalleriesVisible] = useState(false);
  const [addProjectState, setAddProjectState] = useState<AddProjectState>({
    status: "idle",
  });
  const avatarRef = useRef<HTMLButtonElement | null>(null);
  const addProjectInFlight = useRef(false);

  useEffect(() => {
    if (previousPathname.current === location.pathname) return;
    previousPathname.current = location.pathname;
    applyChatIntent("follow-link");
  }, [location.pathname]);

  // ⌃⌥⌘⇧G toggles the review-gallery icons. Matched on `code`: Option
  // rewrites `key` on macOS.
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (
        event.code !== "KeyG" ||
        !(event.ctrlKey && event.altKey && event.metaKey && event.shiftKey) ||
        event.defaultPrevented ||
        event.isComposing ||
        event.repeat
      ) {
        return;
      }
      event.preventDefault();
      setGalleriesVisible((visible) => !visible);
    };

    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, []);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      const destination = destinationForShortcut(event);
      if (
        !destination ||
        event.defaultPrevented ||
        event.isComposing ||
        event.repeat ||
        document.querySelector('[role="dialog"], [aria-modal="true"]')
      ) {
        return;
      }

      event.preventDefault();
      openDestination(destination, navigate);
    };

    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [navigate]);

  function handleSwitched() {
    setSwitcherOpen(false);
    navigate("/");
  }

  async function addProject(path: string) {
    if (addProjectInFlight.current) return;

    addProjectInFlight.current = true;
    setAddProjectState({ status: "adding", path });
    try {
      const initializeResult = await commands.initializeProject(path, null);
      if (initializeResult.status === "error") {
        setAddProjectState({
          status: "error",
          path,
          message: initializeResult.error.message,
        });
        return;
      }

      const selectResult = await commands.setCurrentProject(
        initializeResult.data.slug
      );
      if (selectResult.status === "error") {
        setAddProjectState({
          status: "error",
          path,
          message: selectResult.error.message,
        });
        return;
      }

      selectProjectScope(selectResult.data);
      if (selectResult.data.scope)
        cacheCurrentProject(selectResult.data.scope, {
          slug: initializeResult.data.slug,
          path,
        });
      setAddProjectState({ status: "idle" });
      handleSwitched();
    } catch (error) {
      setAddProjectState({
        status: "error",
        path,
        message:
          error instanceof Error ? error.message : "Failed to add project",
      });
    } finally {
      addProjectInFlight.current = false;
    }
  }

  function retryAddProject() {
    if (addProjectState.status === "error" && addProjectState.path) {
      void addProject(addProjectState.path);
    }
  }

  return (
    <aside
      aria-label="Sidebar navigation"
      className={[
        // Uniform 4px gap (`gap-1`) mirrors the design rail's `.app-rail { gap: 4px }`.
        "relative flex w-12 shrink-0 flex-col items-center gap-1 py-1.5",
        switcherOpen ? "z-(--layer-project-switcher)" : "",
        "bg-[var(--surface-chrome)]",
      ].join(" ")}
    >
      <div className="relative flex h-7 items-center justify-center">
        {project.name ? (
          <ProjectAvatar
            name={project.name}
            path={project.path ?? project.name}
            onClick={() => {
              if (addProjectState.status !== "adding") {
                setSwitcherOpen((value) => !value);
              }
            }}
            buttonRef={avatarRef}
          />
        ) : (
          <button
            type="button"
            onClick={() => navigate("/setup")}
            aria-label="Open a project"
            className="flex h-7 w-7 items-center justify-center rounded-[var(--radius-md)] border border-dashed border-[var(--color-line-strong)] text-[var(--color-fg-mute)] hover:text-[var(--color-accent)]"
          >
            +
          </button>
        )}
        {switcherOpen && (
          <ProjectPopover
            current={project.name}
            anchorRef={avatarRef}
            onClose={() => {
              if (addProjectState.status !== "adding") {
                setSwitcherOpen(false);
              }
            }}
            onSwitched={handleSwitched}
            onAddProject={addProject}
            onAddProjectFailed={(message) => {
              setAddProjectState({ status: "error", path: null, message });
            }}
            addProjectState={addProjectState}
            onRetryAddProject={retryAddProject}
          />
        )}
      </div>
      {/* Thin 20px rule between the project monogram and the nav icons —
          the design rail's `.app-rail hr` (1px, --color-line, 20px wide). */}
      <div
        aria-hidden
        className="my-0.5 h-px w-5 shrink-0 bg-[var(--color-line)]"
      />
      <nav aria-label="Main navigation" className="flex-1">
        <ul role="list" className="flex flex-col items-center gap-1">
          {RAIL_DESTINATIONS.map((destination) => (
            <RailDestination
              key={destination.id}
              destination={destination}
              chatExpanded={chatExpanded}
            />
          ))}
        </ul>
      </nav>
      <ul
        role="list"
        className="flex flex-col items-center gap-1 pb-1"
        data-testid="sidebar-settings-utility"
      >
        {galleriesVisible && (
          <RailLink
            {...THINKING_LINES_GALLERY_NAV_ITEM}
            covered={chatExpanded}
          />
        )}
        <RailDestination
          destination={SETTINGS_DESTINATION}
          chatExpanded={chatExpanded}
          withDot={hasAvailableGuiUpdate}
        />
      </ul>
    </aside>
  );
}
