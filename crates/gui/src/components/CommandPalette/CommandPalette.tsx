import { movePane } from "../../panes/paneFocus";
import { useUIStore } from "../../stores/uiStore";
import { usePreferencesStore, ACCENTS, TYPE_PAIRINGS } from "../../stores/preferencesStore";
import { useCommandOptions } from "./useCommandOptions";
import {useSessionSummaries} from "../../query/localChatSessionQueries";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useLocation, useNavigate } from "react-router-dom";
import { useTasks } from "../../hooks/useTasks";
import { openTaskDraft } from "../TaskDetail/openTaskDraft";
import { useRefreshReviews } from "../../hooks/useRefreshReviews";
import { showsReviews } from "../../reviewRoutes";
import { useWorkflows } from "../../hooks/useWorkflows";
import { NO_FACTORY_SCOPE, factoryNames } from "../../utils/workflowFactory";
import { useChatStore } from "../../stores/chatStore";
import {
  isTextSizePercent,
  TEXT_SIZE_PRESETS,
} from "../../utils/readingAppearance";
import { formatEntityId } from "../shared/EntityId";
import { ChatsTreeList } from "./ChatsTree";
import { PaletteSearch } from "./PaletteSearch";
import { useStartAddProject } from "../AddProject/useStartAddProject";
import { useCurrentSavedProject } from "../ProjectPanel/useCurrentSavedProject";
import { PROJECT_SWITCHER_SHORTCUT } from "../ProjectSwitcher/projectSwitcherModel";
import { draftFactoryName } from "../WorkflowPanel/workflowFields";
import {
  openDestination,
  openNewReview,
  RAIL_DESTINATIONS,
  SETTINGS_DESTINATION,
  shortcutLabel,
  type AppDestinationId,
} from "../../utils/appDestinations";
import { openParakeetPage } from "../../parakeetRoute";
import { applyChatIntent, openFreshChat } from "../../utils/chatVisibility";
import { closeActiveChatPane } from "../../hooks/useChatPaneManagement";
import { CONVERSATION_TAB_ACTIONS, TOGGLE_CHAT_SHORTCUT, shortcutText } from "../ChatWindow/chatShortcuts";
import {
  CHATS_TREE_ID,
  openChatFromPalette,
  useChatsTree,
} from "./useChatsTree";
import {
  CONTEXT_SCOPE_LABEL,
  type ContextScopeId,
  isPaletteShortcut,
  isTypingTarget,
  labelMatchesQuery,
  matchesQuery,
  paletteChatEntries,
  type PaletteItem,
  type PaletteScope,
  wrapIndex,
} from "./paletteModel";
import {
  focusedPaletteScopes,
  type PaletteContextScope,
} from "./paletteScopes";

function conversationTabAccess(action: keyof typeof CONVERSATION_TAB_ACTIONS): Pick<PaletteItem, "access"> {
  const { shortcut } = CONVERSATION_TAB_ACTIONS[action];
  return shortcut ? { access: { key: shortcut } } : {};
}

const SCOPES: { id: PaletteScope; label: string }[] = [
  { id: "all", label: "All" },
  { id: "navigate", label: "Go to" },
  { id: "tasks", label: "Tasks" },
  { id: "chats", label: "Chats" },
  { id: "workflows", label: "Workflows" },
  { id: "actions", label: "Actions" },
];

const SCOPE_HEADINGS: Record<Exclude<PaletteScope, "all">, string> = {
  ...CONTEXT_SCOPE_LABEL,
  navigate: "Go to",
  tasks: "Tasks",
  chats: "Chats",
  workflows: "Workflows",
  actions: "Actions",
};

/** Stable sort: label matches first, then matches only in ID, tags or text. */
function rankByLabel(items: PaletteItem[], query: string): PaletteItem[] {
  if (!query.trim()) return items;
  const strong: PaletteItem[] = [];
  const weak: PaletteItem[] = [];
  for (const item of items) {
    (labelMatchesQuery(item, query) ? strong : weak).push(item);
  }
  return [...strong, ...weak];
}

const NAV_KEYWORDS: Record<AppDestinationId, string> = {
  attention: "home inbox needs you waiting blocked",
  tasks: "tickets epics",
  artifacts: "files documents",
  daemons: "fleet workers",
  design: "atlas design steps factories",
  chat: "conversations chats",
  reviews: "changes branches diff code review",
  settings: "preferences providers",
};

/** Per-scope cap so a long task list never buries navigation and actions. */
const MAX_PER_SCOPE = 8;

/** "/" opens the palette on the list a page used to search on its own. */
function defaultScopeForPath(pathname: string): PaletteScope {
  if (pathname.startsWith("/tasks")) return "tasks";
  if (pathname.startsWith("/design")) return "workflows";
  return "all";
}

const CONTEXT_PLACEHOLDER: Record<ContextScopeId, string> = {
  chat: "Search this chat's commands…",
  files: "Search file commands…",
  discussions: "Search discussion commands…",
  background: "Search background task commands…",
  review: "Search this review's commands…",
};

/**
 * Fixed groups in "All", short lists first so pages and actions are never
 * buried under the (much longer) task list. Focused-area scopes lead.
 */
const GROUP_ORDER: readonly Exclude<PaletteScope, "all">[] = [
  "navigate",
  "actions",
  "chats",
  "workflows",
  "tasks",
];

/**
 * Tab order: the focused area's scopes (innermost first), then Chats next
 * to them, then the app scopes (decision 49d12c2c §4: "Tab reaches This
 * chat, Chats and the app scopes"). Without a focused area, the app order.
 */
function scopeTabs(contexts: readonly PaletteContextScope[]) {
  if (contexts.length === 0) return SCOPES;
  const chats = SCOPES.find((entry) => entry.id === "chats")!;
  return [
    ...contexts.map(({ id, label }) => ({ id, label })),
    chats,
    ...SCOPES.filter((entry) => entry !== chats),
  ];
}

/**
 * ⌘K command palette: one keyboard entry point to navigate, find tasks,
 * reopen chats (including saved history, matched by their linked ticket),
 * and run app actions. ⌘K opens on the focused area's scope (This chat,
 * Files, Discussions, Background tasks, This review) when it offers one; Tab reaches the
 * Chats tree. "/" opens it too, scoped to tasks on task pages. Scope tabs
 * narrow the list; the footer shows the key hints.
 */
const PANE_MOVES = [
  { direction: "left", label: "Go to the pane on the left", arrow: "←" },
  { direction: "right", label: "Go to the pane on the right", arrow: "→" },
  { direction: "up", label: "Go to the pane above", arrow: "↑" },
  { direction: "down", label: "Go to the pane below", arrow: "↓" },
] as const;

export function CommandPalette() {
  const overlay = useUIStore((state) => state.overlay);
  const togglePalette = useUIStore((state) => state.togglePalette);
  const openPalette = useUIStore((state) => state.openPalette);
  const closePalette = useUIStore((state) => state.closePalette);
  const { pathname } = useLocation();

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (isPaletteShortcut(event)) {
        event.preventDefault();
        const { contexts, initial } = focusedPaletteScopes();
        togglePalette(initial, contexts);
        return;
      }
      if (
        event.key === "/" &&
        !event.metaKey &&
        !event.ctrlKey &&
        !event.altKey &&
        useUIStore.getState().overlay.kind !== "command_palette" &&
        !isTypingTarget(event.target)
      ) {
        event.preventDefault();
        openPalette(defaultScopeForPath(pathname));
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [openPalette, pathname, togglePalette]);

  if (overlay.kind !== "command_palette") return null;
  return (
    <PaletteDialog
      initialScope={overlay.scope}
      contexts={overlay.contexts}
      onClose={closePalette}
    />
  );
}

function PaletteDialog({
  initialScope,
  contexts,
  onClose,
}: {
  initialScope: PaletteScope;
  /** The focused area's scopes, each shown under its own scope tab. */
  contexts: readonly PaletteContextScope[];
  onClose: () => void;
}) {
  const scopes = useMemo(() => scopeTabs(contexts), [contexts]);
  const navigate = useNavigate();
  const { pathname } = useLocation();
  const { refresh: refreshReviews } = useRefreshReviews();
  const [query, setQuery] = useState(contexts[0]?.initialQuery ?? "");
  const [scope, setScope] = useState<PaletteScope>(initialScope);
  const [activeIndex, setActiveIndex] = useState(0);
  const inputRef = useRef<HTMLInputElement>(null);
  const listRef = useRef<HTMLDivElement>(null);
  const restoreFocusRef = useRef<Element | null>(document.activeElement);

  const { tasks } = useTasks();
  const { workflows } = useWorkflows();
  const setFactoryName = useUIStore((state) => state.setFactoryName);
  const openFactory = useUIStore((state) => state.openFactory);
  const openWorkflow = useUIStore((state) => state.openWorkflow);
  const sessions = useChatStore((state) => state.sessions);
  const hasActiveTab = useChatStore((state) => state.paneLayout.activeId !== null);
  const localSessionSummaries = useSessionSummaries();
  const openTask = useUIStore((state) => state.openTask);
  const setTheme = usePreferencesStore((state) => state.setTheme);
  const setTypePairing = usePreferencesStore((state) => state.setTypePairing);
  const setTextSize = usePreferencesStore((state) => state.setTextSize);
  const setAccent = usePreferencesStore((state) => state.setAccent);

  const close = useCallback(() => {
    onClose();
    const previous = restoreFocusRef.current;
    if (previous instanceof HTMLElement) previous.focus();
  }, [onClose]);

  const startAddProject = useStartAddProject();
  const currentProject = useCurrentSavedProject();
  const chatsTree = useChatsTree(
    tasks,
    scope === "chats" ? query : "",
    (sessionId) => {
      close();
      openChatFromPalette(sessionId);
    }
  );

  useEffect(() => {
    inputRef.current?.focus();
    // Closed from outside (⌘K again) focus would drop to the body;
    // hand it back so the next ⌘K still opens on the focused area.
    const restore = restoreFocusRef.current;
    return () => {
      const current = document.activeElement;
      if (current && current !== document.body) return;
      if (restore instanceof HTMLElement && restore.isConnected)
        restore.focus();
    };
  }, []);

  const items = useMemo<PaletteItem[]>(() => {
    const nav: PaletteItem[] = [...RAIL_DESTINATIONS, SETTINGS_DESTINATION].map(
      (destination) => ({
        id: `nav-${destination.id}`,
        scope: "navigate",
        label: destination.label,
        keywords: NAV_KEYWORDS[destination.id],
        detail: shortcutLabel(destination) ?? "",
        run: () => {
          openDestination(destination, navigate);
        },
      })
    );
    const actions: PaletteItem[] = [
      {
        id: "action-new-chat",
        scope: "actions",
        label: CONVERSATION_TAB_ACTIONS.open.label,
        ...conversationTabAccess("open"),
        keywords: "new chat start fresh local chat",
        run: async () => { await openFreshChat(); },
      },
      ...(hasActiveTab ? [{
        id: "action-close-tab",
        scope: "actions" as const,
        label: CONVERSATION_TAB_ACTIONS.close.label,
        ...conversationTabAccess("close"),
        keywords: "close chat conversation",
        run: () => { closeActiveChatPane(); },
      }] : []),
      {
        id: "action-new-task",
        scope: "actions",
        label: "New task",
        keywords: "create add ticket epic record draft",
        run: () => { openTaskDraft(tasks); },
      },
      ...(showsReviews(pathname) ? [{
        id: "action-refresh-reviews",
        scope: "actions" as const,
        label: "Refresh",
        hint: "Read GitHub and fetch the remote now",
        keywords: "reviews pull request merged update sync reload",
        everywhere: true,
        run: refreshReviews,
      }] : []),
      {
        id: "action-set-up-dictation",
        scope: "actions",
        label: "Set up dictation",
        keywords: "speech voice microphone parakeet model download",
        everywhere: true,
        run: () => { openParakeetPage(navigate); },
      },
      {
        id: "action-new-review",
        scope: "actions",
        label: "New review",
        keywords: "create start branch diff changes pull request code",
        everywhere: true,
        run: () => { openNewReview(navigate); },
      },
      {
        id: "action-new-artifact",
        scope: "actions",
        label: "New artifact",
        keywords: "create add file document note markdown json html",
        run: () => { useUIStore.getState().openArtifactDraft(null); },
      },
      {
        id: "action-new-workflow",
        scope: "actions",
        label: "New workflow",
        keywords: "create add workflow factory steps pipeline",
        run: () => {
          const { project, openWorkflowDraft } = useUIStore.getState();
          openWorkflowDraft(draftFactoryName(project.factoryName));
        },
      },
      {
        id: "action-switch-project",
        scope: "actions",
        label: "Switch project",
        detail: PROJECT_SWITCHER_SHORTCUT.label,
        keywords: "open change project folder",
        run: () => useUIStore.getState().openSwitcher(),
      },
      {
        id: "action-add-project",
        scope: "actions",
        label: "Add project",
        keywords: "create new open folder repository",
        run: startAddProject,
      },
      ...(currentProject ? [{
        id: "action-project-details",
        scope: "actions" as const,
        label: "Project details",
        detail: currentProject.slug,
        keywords: "ticket prefix numbering keys settings folder",
        run: () => { useUIStore.getState().openProject(currentProject); },
      }] : []),
      {
        id: "action-toggle-chat",
        scope: "actions",
        label: "Toggle chat panel",
        detail: shortcutText(TOGGLE_CHAT_SHORTCUT),
        run: () => {
          applyChatIntent("toggle-side-chat");
        },
      },
      ...PANE_MOVES.map(
        ({ direction, label, arrow }): PaletteItem => ({
          id: `action-pane-${direction}`,
          scope: "actions",
          label,
          detail: `⌘ ⌥ ${arrow}`,
          keywords: "pane focus move switch keyboard panel",
          run: () => {
            requestAnimationFrame(() => { movePane(direction); });
          },
        })
      ),
      {
        id: "action-theme-dark",
        scope: "actions",
        label: "Theme: Dark",
        keywords: "appearance",
        run: () => setTheme("dark"),
      },
      {
        id: "action-theme-light",
        scope: "actions",
        label: "Theme: Light",
        keywords: "appearance",
        run: () => setTheme("light"),
      },
      {
        id: "action-theme-system",
        scope: "actions",
        label: "Theme: System",
        keywords: "appearance",
        run: () => setTheme("system"),
      },
      ...TEXT_SIZE_PRESETS.map(
        ({ value, label, percent }): PaletteItem => ({
          id: `action-text-size-${value}`,
          scope: "actions",
          label: `Text size: ${label}`,
          detail: `${percent}%`,
          keywords: "font size appearance scale",
          run: () => setTextSize(value),
        })
      ),
      ...TYPE_PAIRINGS.map(
        (pairing): PaletteItem => ({
          id: `action-type-${pairing.value}`,
          scope: "actions",
          label: `Typeface: ${pairing.label}`,
          hint: pairing.description,
          keywords: "font appearance typography",
          run: () => setTypePairing(pairing.value),
        })
      ),
      ...ACCENTS.map(
        (accent): PaletteItem => ({
          id: `action-accent-${accent.value}`,
          scope: "actions",
          label: `Accent: ${accent.label}`,
          hint: accent.description,
          keywords: "colour color appearance theme",
          run: () => setAccent(accent.value),
        })
      ),
    ];
    const taskItems: PaletteItem[] = (tasks ?? []).map((task) => ({
      id: `task-${task.id}`,
      scope: "tasks",
      label: task.title,
      detail: formatEntityId(task.id, { taskKey: task.key }),
      keywords: [
        task.id,
        task.key ?? "",
        task.level,
        ...(task.tags ?? []),
        task.description ?? "",
      ].join(" "),
      run: () => openTask(task.id),
    }));
    const taskTitles = new Map(
      (tasks ?? []).map((task) => [task.id, task.title] as const)
    );
    const taskKeys = new Map(
      tasks.flatMap((task) => (task.key ? ([[task.id, task.key]] as const) : []))
    );
    const chatItems: PaletteItem[] = paletteChatEntries(
      [...Object.values(localSessionSummaries), ...Object.values(sessions)],
      taskTitles,
      taskKeys
    ).map((entry) => ({
      id: `chat-${entry.sessionId}`,
      scope: "chats",
      label: entry.label,
      hint: entry.hint,
      detail: entry.detail,
      keywords: entry.keywords,
      run: () => openChatFromPalette(entry.sessionId),
    }));
    const workflowList = workflows ?? [];
    const factoryItems: PaletteItem[] = factoryNames(workflowList).map(
      (name) => ({
        id: `factory-${name}`,
        scope: "workflows",
        label: name,
        hint: "Factory",
        keywords: "factory",
        run: () => {
          openFactory(name, workflowList);
          navigate("/design");
        },
      })
    );
    const workflowItems: PaletteItem[] = workflowList
      .filter((workflow) => workflow.id)
      .map((workflow) => ({
        id: `workflow-${workflow.id}`,
        scope: "workflows",
        label: workflow.name,
        hint: workflow.factory_name ?? undefined,
        detail: workflow.id!.slice(0, 8),
        keywords: `workflow ${workflow.id}`,
        run: () => {
          // Show the workflow inside its factory, then open its inspector.
          setFactoryName(workflow.factory_name ?? NO_FACTORY_SCOPE);
          navigate("/design");
          openWorkflow(workflow.id!);
        },
      }));
    return [
      ...contexts.flatMap((context) =>
        context.items.map((item) => ({ ...item, scope: context.id }))
      ),
      ...nav,
      ...taskItems,
      ...chatItems,
      ...factoryItems,
      ...workflowItems,
      ...actions,
    ];
  }, [
    contexts,
    currentProject,
    hasActiveTab,
    localSessionSummaries,
    navigate,
    openFactory,
    openTask,
    openWorkflow,
    pathname,
    refreshReviews,
    sessions,
    setFactoryName,
    setTheme,
    setTypePairing,
    setTextSize,
    setAccent,
    startAddProject,
    tasks,
    workflows,
  ]);

  const options = useCommandOptions(contexts, scope, query, close);
  const normalGroups = useMemo(() => {
    const order = [...contexts.map((context) => context.id), ...GROUP_ORDER];
    const isFocusedArea = contexts.some((context) => context.id === scope);
    const customPercent = Number(
      /^(?:(?:reading )?text size|font size)\s+(\d{2,3})%?$/i.exec(
        query.trim()
      )?.[1]
    );
    const customSize: PaletteItem[] = isTextSizePercent(customPercent)
      ? [
          {
            id: "action-text-size-custom",
            scope: "actions",
            label: `Text size: ${customPercent}%`,
            run: () => setTextSize(customPercent),
          },
        ]
      : [];
    return order
      .filter((id) => scope === "all" || scope === id)
      .map((id) => ({
        id,
        items: [
          ...(id === "actions" ? customSize : []),
          ...rankByLabel(
            items.filter(
              (item) =>
                (item.scope === id || (isFocusedArea && item.everywhere)) &&
                matchesQuery(item, query)
            ),
            query
          ),
        ].slice(0, scope === "all" ? MAX_PER_SCOPE : undefined),
      }))
      .filter((group) => group.items.length > 0);
  }, [contexts, items, query, scope, setTextSize]);

  const groups = options.command
    ? [{ id: options.command.scope, items: options.matches }]
    : normalGroups;
  const flat = groups.flatMap((group) => group.items);

  useEffect(() => {
    setActiveIndex(options.command && !options.value.trim() ? -1 : 0);
  }, [query, scope, options.command, options.value]);

  useEffect(() => {
    listRef.current
      ?.querySelector<HTMLElement>(`[data-index="${activeIndex}"]`)
      ?.scrollIntoView?.({ block: "nearest" });
  }, [activeIndex]);

  // Focus goes back where ⌘K was pressed first, so an entry acts on the
  // row or field the user was on, as its key would.
  const runItem = (item: PaletteItem | undefined) => {
    if (!item || options.busy) return;
    if (item.argument) {
      setQuery(item.label + " ");
      inputRef.current?.focus();
    } else if (options.command) {
      void options.execute(item);
    } else {
      close();
      void item.run();
    }
  };

  // While a command takes its argument, Backspace on an empty argument
  // returns to the command list and Tab completes the active choice; with the
  // scope tabs hidden, Tab never switches scope.
  const onCommandKey = (event: React.KeyboardEvent): boolean => {
    const command = options.command;
    if (!command) return false;
    if (event.key === "Backspace" && !options.value) {
      setQuery(command.label);
    } else if (event.key === "Tab") {
      // `at` would wrap -1 (nothing chosen yet) to the last choice.
      const selected = activeIndex >= 0 ? flat.at(activeIndex) : undefined;
      if (selected && !event.shiftKey) {
        setQuery(command.label + " " + selected.label);
      }
    } else {
      return false;
    }
    event.preventDefault();
    return true;
  };

  const onKeyDown = (event: React.KeyboardEvent) => {
    if (scope === "chats" && chatsTree.onKeyDown(event)) {
      event.preventDefault();
      return;
    }
    if (onCommandKey(event)) return;
    if (event.key === "Escape") {
      event.preventDefault();
      close();
    } else if (event.key === "ArrowDown") {
      event.preventDefault();
      setActiveIndex((index) => wrapIndex(index, 1, flat.length));
    } else if (event.key === "ArrowUp") {
      event.preventDefault();
      setActiveIndex((index) => wrapIndex(Math.max(index, 0), -1, flat.length));
    } else if (event.key === "Enter") {
      event.preventDefault();
      runItem(flat[activeIndex]);
    } else if (event.key === "Tab") {
      event.preventDefault();
      const current = scopes.findIndex((entry) => entry.id === scope);
      const delta = event.shiftKey ? -1 : 1;
      setScope(scopes[(current + delta + scopes.length) % scopes.length].id);
    }
  };

  const inTree = scope === "chats";
  const activeId = inTree
    ? chatsTree.activeKey
      ? chatsTree.optionId(chatsTree.activeKey)
      : undefined
    : flat[activeIndex]
      ? `palette-option-${flat[activeIndex].id}`
      : undefined;
  const placeholder = inTree
    ? "Search chats, tickets and epics…"
    : (CONTEXT_PLACEHOLDER[scope as ContextScopeId] ??
      "Search tasks, chats, workflows, pages and actions…");
  let index = -1;

  return (
    <div
      className="cmdk-backdrop"
      data-testid="command-palette"
      onMouseDown={(event) => {
        if (event.target === event.currentTarget) close();
      }}
    >
      <div
        className="cmdk"
        role="dialog"
        aria-modal="true"
        aria-label="Command palette"
        onKeyDown={onKeyDown}
      >
        <PaletteSearch
          ref={inputRef}
          command={options.command?.label}
          placeholder={options.command?.argument?.placeholder ?? placeholder}
          value={options.value}
          onQueryChange={(value) => {
            setQuery(
              options.command ? options.command.label + " " + value : value
            );
          }}
          aria-haspopup={inTree ? "tree" : "listbox"}
          aria-controls={inTree ? CHATS_TREE_ID : "command-palette-list"}
          aria-activedescendant={activeId}
          aria-label={
            options.command?.argument?.placeholder ?? "Search commands"
          }
          data-testid="command-palette-input"
        />
        {/* A command taking its argument owns the list; scopes would only
            switch away from it, and Tab completes instead. */}
        <div
          className="cmdk-scopes"
          role="tablist"
          aria-label="Palette scope"
          hidden={!!options.command}
        >
          {scopes.map((entry) => (
            <button
              key={entry.id}
              type="button"
              role="tab"
              aria-selected={scope === entry.id}
              className="cmdk-scope"
              tabIndex={-1}
              onClick={() => {
                setScope(entry.id);
                inputRef.current?.focus();
              }}
            >
              {entry.label}
            </button>
          ))}
        </div>
        {inTree ? (
          <ChatsTreeList tree={chatsTree} />
        ) : (
          <div
            ref={listRef}
            id="command-palette-list"
            className="cmdk-list"
            role="listbox"
            aria-label="Results"
          >
            {options.busy || options.message ? (
              <div className="cmdk-empty" role="status">
                {options.busy ? "Working…" : options.message}
              </div>
            ) : null}
            {flat.length === 0 && !options.message ? (
              <div className="cmdk-empty" role="status">
                No matches
              </div>
            ) : (
              groups.map((group) => (
                <div
                  key={group.id}
                  role="group"
                  aria-label={
                    options.command?.argument?.heading ??
                    SCOPE_HEADINGS[group.id]
                  }
                >
                  <div className="cmdk-heading" aria-hidden="true">
                    {options.command?.argument?.heading ??
                      SCOPE_HEADINGS[group.id]}
                  </div>
                  {group.items.map((item) => {
                    index += 1;
                    const itemIndex = index;
                    return (
                      <div
                        key={item.id}
                        id={`palette-option-${item.id}`}
                        role="option"
                        aria-selected={itemIndex === activeIndex}
                        data-index={itemIndex}
                        className="cmdk-item"
                        onMouseMove={() => setActiveIndex(itemIndex)}
                        onClick={() => runItem(item)}
                      >
                        <span className="cmdk-label">
                          {item.label}
                          {item.argument && "…"}
                        </span>
                        {item.hint && (
                          <span className="cmdk-hint">{item.hint}</span>
                        )}
                        {item.detail && (
                          <span className="cmdk-detail">{item.detail}</span>
                        )}
                        <ItemAccess item={item} />
                      </div>
                    );
                  })}
                </div>
              ))
            )}
          </div>
        )}
        <div className="cmdk-foot" aria-hidden="true">
          <span>
            <kbd className="cmdk-kbd">↑</kbd>
            <kbd className="cmdk-kbd">↓</kbd> navigate
          </span>
          {inTree && (
            <span>
              <kbd className="cmdk-kbd">←</kbd>
              <kbd className="cmdk-kbd">→</kbd> collapse · expand
            </span>
          )}
          {(!options.command || flat[activeIndex]) && (
            <>
              <span>
                <kbd className="cmdk-kbd">↵</kbd>{" "}
                {options.command?.argument?.verb ?? "open"}
              </span>
              <span>
                <kbd className="cmdk-kbd">tab</kbd>{" "}
                {options.command ? "complete" : "scope"}
              </span>
            </>
          )}
          <span>
            <kbd className="cmdk-kbd">esc</kbd> close
          </span>
        </div>
      </div>
    </div>
  );
}

/**
 * A context action's key, so the palette teaches it, or a "palette only"
 * mark for an action no key reaches.
 */
function ItemAccess({ item }: { item: PaletteItem }) {
  if (!item.access) return null;
  if (item.access === "palette-only") {
    return <span className="cmdk-palette-only">palette only</span>;
  }
  return <kbd className="cmdk-kbd cmdk-item-key">{item.access.key}</kbd>;
}
