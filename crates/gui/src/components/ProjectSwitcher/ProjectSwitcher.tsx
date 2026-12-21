import { useUIStore } from "../../stores/uiStore";
import { useEffect, useRef } from "react";
import { createPortal } from "react-dom";
import { Icon } from "../atoms/Icon";
import { Tooltip } from "../atoms/Tooltip";
import {
  isProjectSwitcherShortcut,
  PROJECT_SWITCHER_SHORTCUT,
} from "./projectSwitcherModel";
import { ALL_PROJECTS_LABEL } from "../../stores/conversationScope";
import { useShowsAllProjects } from "../../stores/projectSelection";
import { ChatProjectDialog } from "./ChatProjectDialog";
import { ProjectSwitcherDialog } from "./ProjectSwitcherDialog";

function useProjectSwitcherShortcut() {
  const toggleSwitcher = useUIStore((state) => state.toggleSwitcher);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (
        !isProjectSwitcherShortcut(event) ||
        event.isComposing ||
        event.repeat
      ) {
        return;
      }

      event.preventDefault();
      useUIStore.getState().closePalette();
      toggleSwitcher();
    };

    window.addEventListener("keydown", onKeyDown);
    return () => {
      window.removeEventListener("keydown", onKeyDown);
    };
  }, [toggleSwitcher]);
}

export function ProjectSwitcher({
  name,
  path,
}: {
  name: string | null;
  path: string | null;
}) {
  const overlay = useUIStore((state) => state.overlay);
  const open = overlay.kind === "project_switcher";
  const allProjects = useShowsAllProjects();
  const shownName = name && (allProjects ? ALL_PROJECTS_LABEL : name);
  const toggleSwitcher = useUIStore((state) => state.toggleSwitcher);
  const closeSwitcher = useUIStore((state) => state.closeSwitcher);
  const closeChatProjectPicker = useUIStore(
    (state) => state.closeChatProjectPicker
  );
  const triggerRef = useRef<HTMLButtonElement>(null);

  useProjectSwitcherShortcut();

  return (
    <>
      {shownName && (
        <Tooltip
          placement="bottom"
          className="inline-flex min-w-0"
          label={
            <span className="flex items-center gap-2">
              Switch project
              <kbd className="font-mono text-[var(--color-fg-mute)]">
                {PROJECT_SWITCHER_SHORTCUT.label}
              </kbd>
            </span>
          }
        >
          <button
            ref={triggerRef}
            type="button"
            className="project-switcher-trigger titlebar-button"
            aria-haspopup="dialog"
            aria-expanded={open}
            aria-keyshortcuts={PROJECT_SWITCHER_SHORTCUT.aria}
            aria-label={`Switch project, current: ${shownName}`}
            data-testid="topbar-breadcrumb-project"
            onClick={toggleSwitcher}
          >
            <span className="truncate">{shownName}</span>
            <Icon size="xs" strokeWidth={2}>
              <path d="m7 10 5 5 5-5" />
            </Icon>
          </button>
        </Tooltip>
      )}

      {open &&
        createPortal(
          <ProjectSwitcherDialog
            anchor={triggerRef.current}
            currentPath={path}
            onClose={closeSwitcher}
          />,
          document.body
        )}

      {overlay.kind === "chat_project" &&
        createPortal(
          <ChatProjectDialog
            anchor={triggerRef.current}
            currentPath={path}
            onChoose={overlay.choose}
            onClose={closeChatProjectPicker}
          />,
          document.body
        )}
    </>
  );
}
