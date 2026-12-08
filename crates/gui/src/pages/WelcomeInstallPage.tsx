import { useState, useEffect, useCallback } from "react";
import { useNavigate } from "react-router-dom";
import {
  commands,
  type ComponentStatus,
  type InstallationStatus,
  type InstallSelection,
} from "../bindings";

type Phase = "loading" | "ready" | "installing" | "success" | "error";

type ComponentKey = keyof InstallSelection;

const SUCCESS_REDIRECT_DELAY_MS = 1500;

const COMPONENTS: ReadonlyArray<{
  key: ComponentKey;
  label: string;
  description: string;
  /** Not needed to continue: its absence never routes to this page. */
  optional?: boolean;
}> = [
  {
    key: "cli",
    label: "vtb CLI",
    description:
      "The vertebrae command-line tool used to manage tasks and workflows.",
  },
  {
    key: "daemon",
    label: "vtb-daemon",
    description: "The background workflow runner that executes agents.",
  },
  {
    key: "gate",
    label: "vtb-gate",
    description: "The local MCP permission bridge used by Claude chat.",
  },
  {
    key: "scorer",
    label: "vtb-scorer",
    description:
      "The local code scorer, started on demand by the tools that score code.",
    optional: true,
  },
];

const NOTHING_SELECTED: InstallSelection = {
  cli: false,
  daemon: false,
  gate: false,
  scorer: false,
};

function shouldInstallByDefault(component: ComponentStatus): boolean {
  return component.needs_refresh || !component.installed_at_symlink;
}

/** Pre-check missing and stale managed components; leave current ones. */
function defaultSelection(status: InstallationStatus): InstallSelection {
  return {
    cli: shouldInstallByDefault(status.cli),
    daemon: shouldInstallByDefault(status.daemon),
    gate: shouldInstallByDefault(status.gate),
    scorer: shouldInstallByDefault(status.scorer),
  };
}

/**
 * First-run welcome screen. Asks the user for permission to install the
 * bundled `vtb` (CLI), `vtb-daemon` (background workflow runner),
 * `vtb-gate` (Claude permission bridge), and `vtb-scorer` (local code
 * scorer) sidecars into `~/.local/bin`. The scorer is optional: it is
 * offered here but its absence never routes to this page.
 *
 * This page is intentionally rendered OUTSIDE both `InstallationGuard` and
 * `ProjectGuard` — `InstallationGuard` would otherwise create a redirect
 * loop, and we want users to see this before being asked to pick a project.
 */
export function WelcomeInstallPage() {
  const navigate = useNavigate();
  const [phase, setPhase] = useState<Phase>("loading");
  const [status, setStatus] = useState<InstallationStatus | null>(null);
  const [selection, setSelection] = useState<InstallSelection>(NOTHING_SELECTED);
  const [error, setError] = useState<string | null>(null);

  // Compute "where do we go after the user decides?" — if they already
  // picked a project on a previous launch we send them home; otherwise to
  // the project setup screen.
  const proceedAfterDecision = useCallback(async () => {
    try {
      const result = await commands.hasProjectSelected();
      if (result.status === "ok" && result.data) {
        navigate("/", { replace: true });
        return;
      }
    } catch {
      // fall through to setup
    }
    navigate("/setup", { replace: true });
  }, [navigate]);

  // Load initial installation status so we can pre-check the boxes and
  // surface the symlink target paths.
  useEffect(() => {
    let cancelled = false;
    async function load() {
      try {
        const result = await commands.installationStatus();
        if (cancelled) return;
        if (result.status === "ok") {
          setStatus(result.data);
          setSelection(defaultSelection(result.data));
          setPhase("ready");
        } else {
          setError(result.error.message);
          setPhase("error");
        }
      } catch (e) {
        if (cancelled) return;
        setError(`Failed to query installation status: ${e}`);
        setPhase("error");
      }
    }
    load();
    return () => {
      cancelled = true;
    };
  }, []);

  const handleInstall = async () => {
    setPhase("installing");
    setError(null);
    try {
      const result = await commands.installComponents(selection);
      if (result.status === "ok") {
        setStatus(result.data);
        setPhase("success");
        // Brief success state so the user sees confirmation before we move on.
        setTimeout(() => {
          proceedAfterDecision();
        }, SUCCESS_REDIRECT_DELAY_MS);
      } else {
        setError(result.error.message);
        setPhase("error");
      }
    } catch (e) {
      setError(`Install failed: ${e}`);
      setPhase("error");
    }
  };

  const handleCancel = async () => {
    setError(null);
    try {
      await commands.quitApplication();
    } catch (e) {
      setError(`Failed to quit: ${e}`);
      setPhase("error");
    }
  };

  const isBusy = phase === "installing" || phase === "loading";
  const installButtonDisabled =
    isBusy || COMPONENTS.every(({ key }) => !selection[key]);
  const nothingToInstall =
    status !== null &&
    COMPONENTS.every(
      ({ key }) => status[key].installed_at_symlink && !status[key].needs_refresh
    );

  return (
    <div
      className="flex h-screen w-screen items-center justify-center bg-bg-1 p-8"
      data-testid="welcome-page"
    >
      <div
        className="w-full rounded-xl border border-border bg-bg p-8 shadow-3"
        style={{ maxWidth: "640px", minWidth: "400px" }}
      >
        <div className="mb-6 text-center">
          <h1
            className="mb-2 font-serif text-5xl italic text-[var(--color-fg)]"
            data-testid="welcome-heading"
          >
            Welcome to Vertebrae
          </h1>
          <p className="font-serif text-lg font-light italic text-[var(--color-fg-soft)]">
            Vertebrae needs to install its command-line tools — the{" "}
            <span className="font-mono not-italic">vtb</span> CLI and the{" "}
            <span className="font-mono not-italic">vtb-daemon</span> background
            runner, plus the <span className="font-mono not-italic">vtb-gate</span>{" "}
            permission bridge — on your system before you can continue. Review
            what will be installed below and choose Install to proceed.
          </p>
        </div>

        {phase === "loading" && (
          <div
            className="py-12 text-center text-fg-soft"
            data-testid="welcome-loading"
          >
            Checking installation status...
          </div>
        )}

        {status !== null && phase !== "loading" && (
          <div className="mb-6 space-y-3">
            {COMPONENTS.map(({ key, label, description, optional }) => (
              <ComponentRow
                key={key}
                testId={`welcome-${key}`}
                label={label}
                description={description}
                optional={optional ?? false}
                targetPath={status[key].symlink_path}
                alreadyInstalled={status[key].installed_at_symlink}
                needsRefresh={status[key].needs_refresh}
                onPath={status[key].on_path}
                checked={selection[key]}
                disabled={isBusy}
                onChange={(checked) =>
                  setSelection((current) => ({ ...current, [key]: checked }))
                }
              />
            ))}
          </div>
        )}

        {error && (
          <div
            className="mb-4 rounded-lg border border-err bg-err-wash p-3 text-center text-err"
            data-testid="welcome-error"
          >
            {error}
          </div>
        )}

        {phase === "installing" && (
          <div
            className="mb-4 rounded-lg border border-border bg-bg-2 p-3 text-center text-fg-soft"
            data-testid="welcome-installing"
          >
            Installing components...
          </div>
        )}

        {phase === "success" && (
          <div
            className="mb-4 rounded-lg border border-ok bg-ok-wash p-3 text-center text-ok-fg"
            data-testid="welcome-success"
          >
            Install complete. Continuing...
          </div>
        )}

        <div className="flex items-center justify-end gap-3">
          <button
            onClick={handleCancel}
            disabled={isBusy}
            className="rounded-lg border border-border bg-bg-2 px-4 py-2 text-fg-soft transition-colors hover:border-accent hover:text-fg disabled:cursor-not-allowed disabled:opacity-50"
            data-testid="welcome-cancel"
          >
            Cancel
          </button>
          <button
            onClick={handleInstall}
            disabled={installButtonDisabled || nothingToInstall}
            className="action-primary rounded-lg px-4 py-2 font-medium"
            data-testid="welcome-install"
          >
            {phase === "installing" ? "Installing..." : "Install"}
          </button>
        </div>
      </div>
    </div>
  );
}

interface ComponentRowProps {
  testId: string;
  label: string;
  description: string;
  optional: boolean;
  targetPath: string;
  alreadyInstalled: boolean;
  needsRefresh: boolean;
  onPath: boolean;
  checked: boolean;
  disabled: boolean;
  onChange: (value: boolean) => void;
}

function ComponentRow({
  testId,
  label,
  description,
  optional,
  targetPath,
  alreadyInstalled,
  needsRefresh,
  onPath,
  checked,
  disabled,
  onChange,
}: ComponentRowProps) {
  return (
    <label
      className="flex cursor-pointer items-start gap-3 rounded-lg border border-border bg-bg-2 p-4 transition-colors hover:border-accent"
      data-testid={testId}
    >
      <input
        type="checkbox"
        checked={checked}
        disabled={disabled || (alreadyInstalled && !needsRefresh)}
        onChange={(e) => onChange(e.target.checked)}
        className="mt-1 h-4 w-4 cursor-pointer accent-accent disabled:cursor-not-allowed"
        data-testid={`${testId}-checkbox`}
      />
      <div className="min-w-0 flex-1">
        <div className="flex items-center gap-2">
          <span className="font-medium text-fg">{label}</span>
          {optional && (
            <span
              className="rounded bg-bg px-2 py-0.5 text-secondary text-fg-mute"
              data-testid={`${testId}-optional`}
            >
              optional
            </span>
          )}
          {needsRefresh && (
            <span
              className="rounded bg-accent-wash px-2 py-0.5 text-secondary text-accent"
              data-testid={`${testId}-needs-refresh`}
            >
              update available
            </span>
          )}
          {!needsRefresh && alreadyInstalled && (
            <span
              className="rounded bg-ok-wash px-2 py-0.5 text-secondary text-ok-fg"
              data-testid={`${testId}-already-installed`}
            >
              already installed
            </span>
          )}
          {!needsRefresh && !alreadyInstalled && onPath && (
            <span
              className="rounded bg-bg px-2 py-0.5 text-secondary text-fg-mute"
              data-testid={`${testId}-on-path`}
            >
              found on PATH
            </span>
          )}
        </div>
        <div className="mt-1 text-content text-fg-soft">{description}</div>
        <div className="mt-2 truncate font-mono text-secondary text-fg-mute">
          {targetPath}
        </div>
      </div>
    </label>
  );
}
