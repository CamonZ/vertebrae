import { useEffect, useState, type ReactNode } from "react";
import { useNavigate } from "react-router-dom";
import { commands } from "../bindings";
import { Button } from "../components/atoms/Button";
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
  const navigate = useNavigate();

  return (
    <FirstRunPage
      title="Add your first project"
      lede="This machine is ready. Point Vertebrae at a folder to track its tickets and let agents work in it."
    >
      <Button variant="primary" onClick={() => { void navigate("/setup"); }} data-testid="add-first-project">
        Add project
      </Button>
    </FirstRunPage>
  );
}

export function MachineGuard({ children }: { children: ReactNode }) {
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

type ProjectCheck = "checking" | "selected" | "first_project" | "choose_project";

async function checkProject(): Promise<ProjectCheck> {
  const selected = await commands.hasProjectSelected();
  if (selected.status === "ok" && selected.data) return "selected";

  const projects = await commands.getProjects();
  return projects.status === "ok" && projects.data.length === 0 ? "first_project" : "choose_project";
}

function ProjectGuard({ children }: { children: ReactNode }) {
  const navigate = useNavigate();
  const [check, setCheck] = useState<ProjectCheck>("checking");

  useEffect(() => {
    let cancelled = false;

    void checkProject()
      .catch((): ProjectCheck => "choose_project")
      .then((result) => {
        if (cancelled) return;
        if (result === "choose_project") void navigate("/setup", { replace: true });
        setCheck(result);
      });

    return () => { cancelled = true; };
  }, [navigate]);

  switch (check) {
    case "checking": return <PageChecking label="Loading…" />;
    case "first_project": return <AddFirstProjectEmptyState />;
    case "choose_project": return null;
    case "selected": return <>{children}</>;
  }
}

export function GuardedRoute({ children }: { children: ReactNode }) {
  return (
    <MachineGuard>
      <ProjectGuard>{children}</ProjectGuard>
    </MachineGuard>
  );
}
