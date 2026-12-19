import { useCallback, useEffect, useState } from "react";
import { useNavigate } from "react-router-dom";
import { commands, type ComponentStatus, type InstallationStatus, type InstallSelection } from "../bindings";

type Phase = "loading" | "ready" | "installing" | "success" | "error";
type ComponentKey = keyof InstallSelection;

const SUCCESS_REDIRECT_DELAY_MS = 1500;
const COMPONENTS: ReadonlyArray<{ key: ComponentKey; label: string; description: string; optional?: boolean }> = [
  { key: "cli", label: "vtb CLI", description: "The vertebrae command-line tool used to manage tasks and workflows." },
  { key: "daemon", label: "vtb-daemon", description: "The background workflow runner that executes agents." },
  { key: "gate", label: "vtb-gate", description: "The local MCP permission bridge used by Claude chat." },
  { key: "scorer", label: "vtb-scorer", description: "The local code scorer, started on demand by the tools that score code.", optional: true },
];
const NOTHING_SELECTED: InstallSelection = { cli: false, daemon: false, gate: false, scorer: false };

const shouldInstall = (c: ComponentStatus) => c.needs_refresh || !c.installed_at_symlink;
const defaultSelection = (s: InstallationStatus): InstallSelection => ({
  cli: shouldInstall(s.cli), daemon: shouldInstall(s.daemon), gate: shouldInstall(s.gate), scorer: shouldInstall(s.scorer),
});

function statusBadge(testId: string, c: ComponentStatus) {
  if (c.needs_refresh) return <span className="rounded bg-accent-wash px-2 py-0.5 text-secondary text-accent" data-testid={`${testId}-needs-refresh`}>update available</span>;
  if (c.installed_at_symlink) return <span className="rounded bg-ok-wash px-2 py-0.5 text-secondary text-ok-fg" data-testid={`${testId}-already-installed`}>already installed</span>;
  if (c.on_path) return <span className="rounded bg-bg px-2 py-0.5 text-secondary text-fg-mute" data-testid={`${testId}-on-path`}>found on PATH</span>;
  return null;
}

function ComponentRow(p: {
  testId: string; label: string; description: string; optional: boolean;
  status: ComponentStatus; checked: boolean; disabled: boolean; onChange: (v: boolean) => void;
}) {
  return (
    <label className="flex cursor-pointer items-start gap-3 rounded-lg border border-border bg-bg-2 p-4 transition-colors hover:border-accent" data-testid={p.testId}>
      <input
        type="checkbox" checked={p.checked}
        disabled={p.disabled || (p.status.installed_at_symlink && !p.status.needs_refresh)}
        onChange={(e) => { p.onChange(e.target.checked); }}
        className="mt-1 h-4 w-4 cursor-pointer accent-accent disabled:cursor-not-allowed"
        data-testid={`${p.testId}-checkbox`}
      />
      <div className="min-w-0 flex-1">
        <div className="flex items-center gap-2">
          <span className="font-medium text-fg">{p.label}</span>
          {p.optional && <span className="rounded bg-bg px-2 py-0.5 text-secondary text-fg-mute" data-testid={`${p.testId}-optional`}>optional</span>}
          {statusBadge(p.testId, p.status)}
        </div>
        <div className="mt-1 text-content text-fg-soft">{p.description}</div>
        <div className="mt-2 truncate font-mono text-secondary text-fg-mute">{p.status.symlink_path}</div>
      </div>
    </label>
  );
}

function WelcomeBanners({ phase, error }: { phase: Phase; error: string | null }) {
  return (
    <>
      {error && <div className="mb-4 rounded-lg border border-err bg-err-wash p-3 text-center text-err" data-testid="welcome-error">{error}</div>}
      {phase === "installing" && <div className="mb-4 rounded-lg border border-border bg-bg-2 p-3 text-center text-fg-soft" data-testid="welcome-installing">Installing components...</div>}
      {phase === "success" && <div className="mb-4 rounded-lg border border-ok bg-ok-wash p-3 text-center text-ok-fg" data-testid="welcome-success">Install complete. Continuing...</div>}
    </>
  );
}

export function WelcomeInstallPage() {
  const navigate = useNavigate();
  const [phase, setPhase] = useState<Phase>("loading");
  const [status, setStatus] = useState<InstallationStatus | null>(null);
  const [selection, setSelection] = useState<InstallSelection>(NOTHING_SELECTED);
  const [error, setError] = useState<string | null>(null);

  const proceedAfterDecision = useCallback(async () => {
    try {
      const result = await commands.hasProjectSelected();
      if (result.status === "ok" && result.data) { void navigate("/", { replace: true }); return; }
    } catch { /* fall through to setup */ }
    void navigate("/setup", { replace: true });
  }, [navigate]);

  useEffect(() => {
    let cancelled = false;
    void commands.installationStatus()
      .then((res) => {
        if (cancelled) return;
        if (res.status === "ok") { setStatus(res.data); setSelection(defaultSelection(res.data)); setPhase("ready"); }
        else { setError(res.error.message); setPhase("error"); }
      })
      .catch((e: unknown) => {
        if (!cancelled) { setError(`Failed to query installation status: ${String(e)}`); setPhase("error"); }
      });
    return () => { cancelled = true; };
  }, []);

  const handleInstall = async () => {
    setPhase("installing");
    setError(null);
    try {
      const res = await commands.installComponents(selection);
      if (res.status === "ok") {
        setStatus(res.data);
        setPhase("success");
        setTimeout(() => { void proceedAfterDecision(); }, SUCCESS_REDIRECT_DELAY_MS);
      } else { setError(res.error.message); setPhase("error"); }
    } catch (e: unknown) { setError(`Install failed: ${String(e)}`); setPhase("error"); }
  };

  const handleCancel = async () => {
    setError(null);
    try { await commands.quitApplication(); }
    catch (e: unknown) { setError(`Failed to quit: ${String(e)}`); setPhase("error"); }
  };

  const isBusy = phase === "installing" || phase === "loading";
  const allCurrent = status !== null && COMPONENTS.every(({ key }) => !shouldInstall(status[key]));
  const disableInstall = isBusy || allCurrent || COMPONENTS.every(({ key }) => !selection[key]);

  return (
    <div className="flex h-screen w-screen items-center justify-center bg-bg-1 p-8" data-testid="welcome-page">
      <div className="w-full rounded-xl border border-border bg-bg p-8 shadow-3" style={{ maxWidth: "640px", minWidth: "400px" }}>
        <div className="mb-6 text-center">
          <h1 className="mb-2 font-serif text-5xl italic text-[var(--color-fg)]" data-testid="welcome-heading">Welcome to Vertebrae</h1>
          <p className="font-serif text-lg font-light italic text-[var(--color-fg-soft)]">
            Vertebrae needs to install its command-line tools — the <span className="font-mono not-italic">vtb</span> CLI and the{" "}
            <span className="font-mono not-italic">vtb-daemon</span> background runner, plus the <span className="font-mono not-italic">vtb-gate</span>{" "}
            permission bridge — on your system before you can continue. Review what will be installed below and choose Install to proceed.
          </p>
        </div>

        {phase === "loading" && <div className="py-12 text-center text-fg-soft" data-testid="welcome-loading">Checking installation status...</div>}
        {status !== null && phase !== "loading" && (
          <div className="mb-6 space-y-3">
            {COMPONENTS.map(({ key, label, description, optional }) => (
              <ComponentRow
                key={key} testId={`welcome-${key}`} label={label} description={description}
                optional={optional ?? false} status={status[key]} checked={selection[key]} disabled={isBusy}
                onChange={(checked) => { setSelection((cur) => ({ ...cur, [key]: checked })); }}
              />
            ))}
          </div>
        )}
        <WelcomeBanners phase={phase} error={error} />

        <div className="flex items-center justify-end gap-3">
          <button
            onClick={() => { void handleCancel(); }} disabled={isBusy}
            className="rounded-lg border border-border bg-bg-2 px-4 py-2 text-fg-soft transition-colors hover:border-accent hover:text-fg disabled:cursor-not-allowed disabled:opacity-50"
            data-testid="welcome-cancel"
          >
            Cancel
          </button>
          <button onClick={() => { void handleInstall(); }} disabled={disableInstall} className="action-primary rounded-lg px-4 py-2 font-medium" data-testid="welcome-install">
            {phase === "installing" ? "Installing..." : "Install"}
          </button>
        </div>
      </div>
    </div>
  );
}
