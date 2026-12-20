import { useEffect, useRef, useState } from "react";
import { Badge } from "../components/atoms/Badge";
import { Button } from "../components/atoms/Button";
import { Modal } from "../components/molecules/Modal";
import { SettingsNavTree } from "../components/settings/SettingsNavTree";
import { SharedConfigSettings, type ConfigSection } from "../components/settings/SharedConfigSettings";
import { VertebraeModelSettings } from "../components/settings/vertebraeModel/VertebraeModelSettings";
import { useGuiUpdateStore, type GuiUpdateInfo, type GuiUpdateState, type LocalBackendUpdateInfo } from "../stores/guiUpdateStore";
import { MachineSetupChecklist } from "../machineSetup/MachineSetupChecklist";
import { useUIStore } from "../stores/uiStore";
import { adoptLocalBackend, applyApprovedGuiUpdate, applyApprovedLocalBackendUpdate, refreshLocalBackendUpdateState } from "../update";
import { AppearanceSection } from "./settings/AppearanceSection";
import { ChatSection } from "./settings/ChatSection";
import { CodeEditorSection } from "./settings/CodeEditorSection";
import { SaveIndicator } from "./settings/SettingsPrimitives";
import { AdoptLocalBackendDialog, ReviewLocalBackendUpdateDialog, ReviewUpdateDialog } from "./settings/UpdateDialogs";
import { hasAvailableUpdate } from "./settings/updateHelpers";
import { UpdatesSection } from "./settings/UpdatesSection";
import {
  CONFIG_SECTIONS,
  SETTINGS_COPY,
  useExternalEditors,
  useHarnessCatalog,
  useLocalBackendProgressListener,
  type SettingsSection,
} from "./settings/useSettingsData";

function SettingsUpdateDialogs(p: {
  updateState: GuiUpdateState; reviewOpen: boolean; backendReviewOpen: boolean; adoptionReviewOpen: boolean;
  onCloseReview: () => void; onCloseBackendReview: () => void; onCloseAdoptionReview: () => void;
  onApproveUpdate: (u: GuiUpdateInfo) => void; onApproveBackendUpdate: (u: LocalBackendUpdateInfo) => void;
}) {
  return (
    <>
      {p.reviewOpen && p.updateState.available && hasAvailableUpdate(p.updateState) && (
        <ReviewUpdateDialog
          update={p.updateState.available}
          stale={p.updateState.status === "error" || p.updateState.status === "stale"}
          onApprove={p.onApproveUpdate}
          onClose={p.onCloseReview}
        />
      )}
      {p.backendReviewOpen && p.updateState.localBackend.update && (
        <ReviewLocalBackendUpdateDialog
          update={p.updateState.localBackend.update}
          onApprove={p.onApproveBackendUpdate}
          onClose={p.onCloseBackendReview}
        />
      )}
      {p.adoptionReviewOpen && (
        <AdoptLocalBackendDialog
          message={p.updateState.localBackend.adoptionMessage}
          onConfirm={() => { p.onCloseAdoptionReview(); void adoptLocalBackend(); }}
          onClose={p.onCloseAdoptionReview}
        />
      )}
    </>
  );
}

function buildNavGroups(updateIsAvailable: boolean) {
  return [
    {
      label: "General",
      items: [
        { section: "chat" as const, label: "Chat", testId: "settings-nav-chat" },
        { section: "appearance" as const, label: "Appearance", testId: "settings-nav-appearance" },
        { section: "code_editor" as const, label: "Diffs & code editor", testId: "settings-nav-code-editor" },
      ],
    },
    {
      label: "Models",
      items: [
        { section: "providers" as const, label: "Providers & Models", testId: "settings-nav-providers" },
        { section: "decision_model" as const, label: "Decision Model", testId: "settings-nav-decision_model" },
      ],
    },
    {
      label: "System",
      items: [
        { section: "machine" as const, label: "This machine", testId: "settings-nav-machine" },
        { section: "connection" as const, label: "Connection", testId: "settings-nav-connection" },
        {
          section: "updates" as const,
          label: "Updates",
          testId: "settings-nav-updates",
          ...(updateIsAvailable
            ? { trailing: <span aria-label="1 update available"><Badge count={1} intent="accent" testId="settings-nav-updates-badge" /></span> }
            : {}),
        },
        { section: "observability" as const, label: "Observability", testId: "settings-nav-observability" },
      ],
    },
  ];
}

function SettingsSectionBody(p: {
  activeSection: SettingsSection; catalog: ReturnType<typeof useHarnessCatalog>["catalog"];
  isLoading: boolean; error: string | null; editors: ReturnType<typeof useExternalEditors>;
  updateState: GuiUpdateState; onDirty: (d: boolean) => void; onBusy: (b: boolean) => void;
  onSaved: () => void; onReview: () => void; onReviewBackend: () => void; onAdoptBackend: () => void;
}) {
  if (CONFIG_SECTIONS.has(p.activeSection)) {
    return (
      <>
        <SharedConfigSettings key={p.activeSection} section={p.activeSection as ConfigSection} onDirty={p.onDirty} onBusy={p.onBusy} />
        {p.activeSection === "providers" && <VertebraeModelSettings />}
      </>
    );
  }
  if (p.activeSection === "appearance") return <AppearanceSection onSaved={p.onSaved} />;
  if (p.activeSection === "machine") return <div className="mt-7"><MachineSetupChecklist /></div>;
  if (p.activeSection === "code_editor") {
    return (
      <CodeEditorSection
        catalog={p.catalog} isLoading={p.isLoading} error={p.error}
        externalEditors={p.editors.editors} externalEditorsLoading={p.editors.loading} externalEditorsError={p.editors.error}
        onSaved={p.onSaved}
      />
    );
  }
  if (p.activeSection === "updates") {
    return (
      <UpdatesSection
        state={p.updateState} onReview={p.onReview} onReviewBackend={p.onReviewBackend}
        onAdoptBackend={p.onAdoptBackend} onCheckBackend={() => { void refreshLocalBackendUpdateState(); }}
      />
    );
  }
  return <ChatSection catalog={p.catalog} isLoading={p.isLoading} error={p.error} onSaved={p.onSaved} />;
}

export interface SettingsPageProps {
  onApproveUpdate?: (update: GuiUpdateInfo) => void;
  onApproveLocalBackendUpdate?: (update: LocalBackendUpdateInfo) => void;
}

export function SettingsPage({ onApproveUpdate, onApproveLocalBackendUpdate }: SettingsPageProps = {}) {
  useLocalBackendProgressListener();
  const settingsContentRef = useRef<HTMLElement>(null);
  const revision = useUIStore((s) => s.chrome.revision);
  const { catalog, error, isLoading } = useHarnessCatalog(revision);
  const [activeSection, setActiveSection] = useState<SettingsSection>("chat");
  const editors = useExternalEditors(activeSection === "code_editor");
  const [savedFeedback, setSavedFeedback] = useState(false);
  const [configDirty, setConfigDirty] = useState(false);
  const [configBusy, setConfigBusy] = useState(false);
  const [pendingSection, setPendingSection] = useState<SettingsSection | null>(null);
  const [reviewOpen, setReviewOpen] = useState(false);
  const [backendReviewOpen, setBackendReviewOpen] = useState(false);
  const [adoptionReviewOpen, setAdoptionReviewOpen] = useState(false);
  const updateState = useGuiUpdateStore();

  useEffect(() => {
    if (!savedFeedback) return;
    const timeout = window.setTimeout(() => { setSavedFeedback(false); }, 1200);
    return () => { window.clearTimeout(timeout); };
  }, [savedFeedback]);

  const markSaved = () => { setSavedFeedback(true); };
  const selectSection = (section: SettingsSection) => {
    if (section === activeSection || configBusy) return;
    if (configDirty) setPendingSection(section);
    else setActiveSection(section);
  };
  const updateIsAvailable = hasAvailableUpdate(updateState) || updateState.localBackend.update !== null;
  const approveUpdate = onApproveUpdate ?? ((u: GuiUpdateInfo) => { void applyApprovedGuiUpdate(u); });
  const approveBackendUpdate = onApproveLocalBackendUpdate ?? ((u: LocalBackendUpdateInfo) => { void applyApprovedLocalBackendUpdate(u); });

  return (
    <main className="flex h-full min-h-0 flex-col overflow-hidden lg:flex-row" data-testid="settings-page">
      <aside className="split-nav shrink-0 px-3 py-5 lg:w-60 lg:px-3 lg:py-8" aria-label="Settings sections">
        <p className="split-nav-title">Settings</p>
        <SettingsNavTree<SettingsSection> activeSection={activeSection} onSelect={selectSection} contentRef={settingsContentRef} groups={buildNavGroups(updateIsAvailable)} />
      </aside>
      <section ref={settingsContentRef} className="split-main min-w-0 flex-1 overflow-y-auto px-6 py-8 lg:px-12 lg:py-10">
        <div className="mx-auto max-w-4xl">
          <header className="flex items-start justify-between gap-4 border-b border-[var(--color-line)] pb-7">
            <div className="max-w-2xl">
              <h1 className="font-serif text-4xl text-[var(--color-fg)]">{SETTINGS_COPY[activeSection].title}</h1>
              <p className="mt-3 text-content leading-7 text-[var(--color-fg-soft)]">{SETTINGS_COPY[activeSection].description}</p>
            </div>
            <SaveIndicator visible={savedFeedback} />
          </header>
          <SettingsSectionBody
            activeSection={activeSection} catalog={catalog} isLoading={isLoading} error={error} editors={editors}
            updateState={updateState} onDirty={setConfigDirty} onBusy={setConfigBusy} onSaved={markSaved}
            onReview={() => { if (updateState.available && hasAvailableUpdate(updateState)) setReviewOpen(true); }}
            onReviewBackend={() => { if (updateState.localBackend.update) setBackendReviewOpen(true); }}
            onAdoptBackend={() => { if (updateState.localBackend.management === "adoptable_legacy") setAdoptionReviewOpen(true); }}
          />
          <Modal open={pendingSection !== null} onClose={() => { setPendingSection(null); }} title="Unsaved settings">
            <p className="mb-5 text-content">Discard your unsaved settings changes and switch sections?</p>
            <div className="flex gap-3">
              <Button onClick={() => { setPendingSection(null); }}>Keep editing</Button>
              <Button variant="danger" onClick={() => { if (pendingSection) setActiveSection(pendingSection); setConfigDirty(false); setPendingSection(null); }}>
                Discard and switch
              </Button>
            </div>
          </Modal>
        </div>
      </section>
      <SettingsUpdateDialogs
        updateState={updateState} reviewOpen={reviewOpen} backendReviewOpen={backendReviewOpen} adoptionReviewOpen={adoptionReviewOpen}
        onCloseReview={() => { setReviewOpen(false); }} onCloseBackendReview={() => { setBackendReviewOpen(false); }}
        onCloseAdoptionReview={() => { setAdoptionReviewOpen(false); }} onApproveUpdate={approveUpdate} onApproveBackendUpdate={approveBackendUpdate}
      />
    </main>
  );
}
