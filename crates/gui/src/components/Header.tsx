import { useLocation } from "react-router-dom";
import { useUIStore } from "../stores/uiStore";
import { useCurrentProject } from "../hooks/useCurrentProject";
import { useShowsAllProjects } from "../stores/projectSelection";
import { NotificationsTrigger } from "./Notifications";
import { ProjectSwitcher } from "./ProjectSwitcher/ProjectSwitcher";
import { TitleBarChatTabs } from "./ChatWindow";
import { useChatPageShown } from "../utils/chatVisibility";
import { pageDestinationAt } from "../utils/appDestinations";
import appIcon from "../assets/app-icon.png";

const IS_MACOS =
  typeof navigator !== "undefined" && /Mac/i.test(navigator.userAgent);

function BrandMark() {
  return (
    <img
      data-testid="topbar-brand"
      src={appIcon}
      alt="Vertebrae"
      width={20}
      height={20}
      draggable={false}
      className="pointer-events-none block h-5 w-5 shrink-0 select-none rounded-[5px]"
    />
  );
}

function Crumb({ label, testId }: { label: string; testId: string }) {
  return (
    <span
      data-testid={testId}
      title={label}
      className="pointer-events-none flex min-w-0 items-center text-[var(--color-fg-faint)]"
    >
      <span aria-hidden className="mx-1.5 text-[var(--color-fg-ghost)]">
        ›
      </span>
      <span className="truncate font-sans text-content font-medium text-[var(--color-fg)]">
        {label}
      </span>
    </span>
  );
}

export function Header() {
  const project = useCurrentProject();
  const headerActions = useUIStore((s) => s.chrome.headerActions);
  const chatShown = useChatPageShown();
  const { pathname } = useLocation();
  const page = chatShown ? undefined : pageDestinationAt(pathname);
  const allProjects = useShowsAllProjects();
  const pageProject = allProjects && page?.projectScoped ? project.name : null;

  return (
    <header
      role="banner"
      data-tauri-drag-region
      className={[
        "titlebar relative flex h-[38px] shrink-0 items-center gap-3",
        "bg-[var(--surface-chrome)] pr-4",
        IS_MACOS ? "pl-[78px]" : "pl-4",
        "font-sans text-meta text-[var(--color-fg-mute)]",
      ].join(" ")}
    >
      <BrandMark />
      <span className="flex shrink-0 items-center pl-1">
        <span className="flex min-w-0 max-w-64 items-center">
          <ProjectSwitcher name={project.name} path={project.path} />
        </span>
        {pageProject && (
          <span className="flex min-w-0 max-w-48">
            <Crumb label={pageProject} testId="topbar-page-project" />
          </span>
        )}
        {page && <Crumb label={page.label} testId="topbar-page" />}
      </span>
      <TitleBarChatTabs />
      <span
        data-tauri-drag-region
        data-testid="topbar-drag-gap"
        aria-hidden
        className="w-12 shrink-0 self-stretch"
      />
      <div
        data-testid="topbar-activity"
        className="titlebar-button flex shrink-0 items-center gap-3"
      >
        {!chatShown && headerActions}
        <NotificationsTrigger />
      </div>
    </header>
  );
}
