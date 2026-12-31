import { useState, type ReactNode } from "react";
import { useQuery } from "@tanstack/react-query";
import { FirstProjectForm } from "../components/AddProject/FirstProjectForm";
import { Button } from "../components/atoms/Button";
import { PROJECT_SWITCHER_SHORTCUT } from "../components/ProjectSwitcher/projectSwitcherModel";
import { queryClient } from "../query/queryClient";
import { savedProjectsOptions } from "../query/savedProjects";
import { useSelectedProjectScope } from "../stores/projectSelection";
import { useUIStore } from "../stores/uiStore";
import { MachineSetupChecklist } from "./MachineSetupChecklist";
import { useMachineReadiness } from "./useMachineSetup";

const forcedFirstRun = { holding: import.meta.env.DEV && import.meta.env.VITE_FORCE_WELCOME === "1" };

function FirstRunPage({ title, lede, children }: { title: string; lede: string; children: ReactNode }) {
  return (
    <main className="h-full overflow-y-auto" data-testid="first-run-page">
      <div className="mx-auto max-w-4xl px-6 py-8 lg:px-12 lg:py-10">
        <header className="max-w-2xl pb-7">
          <h1 className="font-serif text-4xl text-[var(--color-fg)]">{title}</h1>
          <p className="mt-3 text-content leading-7 text-[var(--color-fg-soft)]">{lede}</p>
        </header>
        {children}
      </div>
    </main>
  );
}

function PageChecking({ label }: { label: string }) {
  return (
    <div role="status" className="flex h-full items-center justify-center text-content text-[var(--color-fg-mute)]">
      {label}
    </div>
  );
}

function MachineSetupEmptyState({ onContinue }: { onContinue: (() => void) | null }) {
  return (
    <FirstRunPage
      title="Set up this machine"
      lede="Choose where your backend runs. Vertebrae installs its tools and registers this computer to run agents."
    >
      <MachineSetupChecklist />

      {onContinue && (
        <div className="flex justify-end pt-6">
          <Button variant="primary" onClick={onContinue}>Continue</Button>
        </div>
      )}
    </FirstRunPage>
  );
}

function AddFirstProjectEmptyState() {
  return (
    <FirstRunPage
      title="Add your first project"
      lede="This machine is ready. Point Vertebrae at a folder to track its tickets and let agents work in it."
    >
      <FirstProjectForm />
    </FirstRunPage>
  );
}

function PickProjectEmptyState() {
  const openSwitcher = useUIStore((state) => state.openSwitcher);
  const openProjectDraft = useUIStore((state) => state.openProjectDraft);
  const addingProject = useUIStore((state) => state.project.selection?.type === "project_draft");

  return (
    <FirstRunPage title="Pick a project" lede="This page shows one project at a time. Pick one to see it here, or add a new one.">
      <div className="flex items-center gap-2">
        <Button variant={addingProject ? "secondary" : "primary"} onClick={openSwitcher} aria-keyshortcuts={PROJECT_SWITCHER_SHORTCUT.aria} data-testid="pick-project">
          Pick a project
          <kbd className="ml-2 font-mono text-secondary">{PROJECT_SWITCHER_SHORTCUT.label}</kbd>
        </Button>
        <Button variant="ghost" onClick={openProjectDraft}>Add project…</Button>
      </div>
    </FirstRunPage>
  );
}

function SetupGate({ children }: { children: ReactNode }) {
  const readiness = useMachineReadiness();
  const [holdingForcedRun, setHoldingForcedRun] = useState(forcedFirstRun.holding);
  const [settingUp, setSettingUp] = useState(false);

  if (readiness === "needs_setup" && !settingUp) setSettingUp(true);
  const showSetup = readiness === "needs_setup" || holdingForcedRun || (settingUp && readiness === "checking");

  if (readiness === "checking" && !showSetup) return <PageChecking label="Checking this machine…" />;

  if (showSetup) {
    const release = readiness === "ready" ? () => { forcedFirstRun.holding = false; setHoldingForcedRun(false); } : null;
    return <MachineSetupEmptyState onContinue={release} />;
  }

  return <>{children}</>;
}

// `staysOpen` is for a page that has the setup checklist itself: once open, it stays
// open while this computer is set up again, for example for another account.
export function MachineGuard({ children, staysOpen = false }: { children: ReactNode; staysOpen?: boolean }) {
  const readiness = useMachineReadiness();
  const [opened, setOpened] = useState(false);

  if (staysOpen && readiness === "ready" && !opened && !forcedFirstRun.holding) setOpened(true);

  return opened ? <>{children}</> : <SetupGate>{children}</SetupGate>;
}

function NoProjectPrompt() {
  const projects = useQuery({ ...savedProjectsOptions(null), staleTime: 0 }, queryClient);

  if (projects.isPending) return <PageChecking label="Loading…" />;
  if (projects.data?.length === 0) return <AddFirstProjectEmptyState />;

  return <PickProjectEmptyState />;
}

function ProjectGuard({ children }: { children: ReactNode }) {
  const selected = useSelectedProjectScope();

  return selected ? <>{children}</> : <NoProjectPrompt />;
}

export function GuardedRoute({ children }: { children: ReactNode }) {
  return (
    <MachineGuard>
      <ProjectGuard>{children}</ProjectGuard>
    </MachineGuard>
  );
}
