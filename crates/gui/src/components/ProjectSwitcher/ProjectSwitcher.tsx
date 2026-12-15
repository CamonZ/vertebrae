import { useCallback, useEffect, useRef } from "react";
import { createPortal } from "react-dom";
import { useLocation, useNavigate } from "react-router-dom";
import { useCommandPaletteStore } from "../../stores/commandPaletteStore";
import { useProjectSwitcherStore } from "../../stores/projectSwitcherStore";
import { Icon } from "../atoms/Icon";
import { Tooltip } from "../atoms/Tooltip";
import {
  isProjectSwitcherShortcut,
  PROJECT_SWITCHER_SHORTCUT,
} from "./projectSwitcherModel";
import { ProjectSwitcherDialog } from "./ProjectSwitcherDialog";
import { useAddProject } from "./useAddProject";

function useProjectSwitcherShortcut() {
  const toggleSwitcher = useProjectSwitcherStore(
    (state) => state.toggleSwitcher
  );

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
      useCommandPaletteStore.getState().closePalette();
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
  const navigate = useNavigate();
  const { pathname, search } = useLocation();
  const open = useProjectSwitcherStore((state) => state.open);
  const toggleSwitcher = useProjectSwitcherStore(
    (state) => state.toggleSwitcher
  );
  const closeSwitcher = useProjectSwitcherStore((state) => state.closeSwitcher);
  const triggerRef = useRef<HTMLButtonElement>(null);

  const onSwitched = useCallback(() => {
    closeSwitcher();

    if (search) {
      void navigate(pathname, { replace: true });
    }
  }, [closeSwitcher, navigate, pathname, search]);

  const addProject = useAddProject(onSwitched);
  const close = addProject.state.status === "adding" ? () => {} : closeSwitcher;

  useProjectSwitcherShortcut();

  return (
    <>
      {name && (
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
            aria-label={`Switch project, current: ${name}`}
            data-testid="topbar-breadcrumb-project"
            onClick={toggleSwitcher}
          >
            <span className="truncate">{name}</span>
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
            addProject={addProject}
            onClose={close}
            onSwitched={onSwitched}
          />,
          document.body
        )}
    </>
  );
}
