import { invoke } from "@tauri-apps/api/core";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter } from "react-router-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { initialLocalBackendUpdateState, resetLocalBackendUpdateState, useLocalBackendUpdateStore, type LocalBackendUpdateState } from "../stores/localBackendUpdateStore";
import { usePreferencesStore } from "../stores/preferencesStore";
import { chooseDropdownValue, dropdownOptions, dropdownOptionValues, getDropdownOption } from "../test/dropdown";
import { inlineDiscussionCatalog } from "../test/inlineDiscussionCatalog";
import { withBuiltinProviders } from "../test/localChatCatalog";
import { OFFER, updateStatus } from "../test/updateStatus";
import { codeThemesFor, DEFAULT_DIFF_PREFERENCES } from "../utils/codeAppearance";
import { useLocalChatDefaultsStore } from "../utils/localChatDefaults";
import { SettingsPage, type SettingsPageProps } from "./SettingsPage";

const mockHarnesses = vi.fn();
const mockEditors = vi.fn();
const mockUpdateStatus = vi.fn();
const mockProgressListen = vi.fn();
const invokeMock = vi.mocked(invoke);

vi.mock("../components/thread/toolChange/PatchFiles", () => ({
  default: ({ patch }: { patch: string }) => <div data-testid="preview-patch-files">{patch}</div>,
}));
vi.mock("../components/shared/CodeSnippet", () => ({
  default: ({ source }: { source: string }) => <div data-testid="preview-code-snippet">{source}</div>,
}));
vi.mock("../bindings", () => ({
  commands: {
    getSupportedLocalChatHarnesses: (...args: unknown[]): unknown => mockHarnesses(...args),
    getLocalFontFamilies: () => Promise.resolve({ status: "ok", data: ["Georgia", "Menlo"] }),
    getLocalFileEditors: (...args: unknown[]): unknown => mockEditors(...args),
    updateStatus: (): unknown => mockUpdateStatus(),
    adoptLocalBackend: (confirmed: boolean) => invoke("adopt_local_backend", { confirmed }).then((data) => ({ status: "ok", data })),
    checkLocalBackendUpdate: () => invoke("check_local_backend_update").then((data) => ({ status: "ok", data })),
  },
  events: { localBackendProgressEvent: { listen: (...args: unknown[]): unknown => mockProgressListen(...args) } },
}));

const catalog = withBuiltinProviders({
  default_harness: "claude" as const,
  harnesses: [
    {
      harness: "claude" as const, label: "Claude", available: true, unavailable_reason: null, default_model_id: "sonnet",
      models: [{ id: "sonnet", label: "Sonnet" }, { id: "opus", label: "Opus" }],
      default_reasoning_effort: null, reasoning_efforts: [],
      permission_modes: [{ id: "default" as const, label: "Ask before edits", is_default: true }, { id: "plan" as const, label: "Plan mode", is_default: false }],
      supports_resume: true,
    },
    {
      harness: "codex" as const, label: "Codex", available: true, unavailable_reason: null, default_model_id: "gpt-5.6-luna",
      models: [{ id: "gpt-5.6-luna", label: "GPT-5.6-Luna", supported_reasoning_effort_ids: ["medium", "high"], supported_speed_tier_ids: ["default", "fast"] }],
      default_reasoning_effort: "medium",
      reasoning_efforts: [{ id: "medium", label: "Medium" }, { id: "high", label: "High" }],
      speed_tiers: [{ id: "default", label: "Standard", is_default: true }, { id: "fast", label: "Fast", is_default: false }],
      permission_modes: [{ id: "default" as const, label: "Default", is_default: true }, { id: "bypassPermissions" as const, label: "Full access", is_default: false }],
      supports_resume: true,
    },
  ],
});

const renderPage = (props: SettingsPageProps = {}) => render(
  <QueryClientProvider client={new QueryClient()}>
    <MemoryRouter><SettingsPage {...props} /></MemoryRouter>
  </QueryClientProvider>
);
const setBackend = (patch: Partial<LocalBackendUpdateState>) => { useLocalBackendUpdateStore.setState({ ...initialLocalBackendUpdateState, ...patch }); };

describe("SettingsPage", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    invokeMock.mockReset();
    window.localStorage.clear();
    resetLocalBackendUpdateState();
    useLocalChatDefaultsStore.setState({ defaults: {}, defaultProvider: null, storageWarning: null });
    usePreferencesStore.setState({
      inlineDiscussionPreference: { mode: "follow" }, theme: "system", textSize: "default",
      customTypefaces: {}, useCustomTypeface: false, customTypefaceBase: null, thinkingIndicatorStyle: "shimmer",
      externalEditor: "", codeThemeDark: "pierre-dark", codeThemeLight: "pierre-light",
      diffPreferences: DEFAULT_DIFF_PREFERENCES, inlineCodeForeground: null, inlineCodeBackground: null,
    });
    mockHarnesses.mockResolvedValue({ status: "ok", data: catalog });
    mockUpdateStatus.mockResolvedValue({ status: "ok", data: updateStatus() });
    mockProgressListen.mockResolvedValue(() => undefined);
    mockEditors.mockResolvedValue({
      status: "ok",
      data: [{ id: "app:/Applications/Visual Studio Code.app", name: "Visual Studio Code", path: "/Applications/Visual Studio Code.app" }],
    });
  });

  it("renders harness defaults, custom providers, thinking indicator, and gate steering", async () => {
    const user = userEvent.setup();
    mockHarnesses.mockResolvedValue({
      status: "ok",
      data: withBuiltinProviders(catalog, [{
        id: "openrouter", label: "openrouter", harness: "claude", custom: true, available: true,
        unavailable_reason: null, models: [{ id: "moonshotai/kimi-k2", label: "moonshotai/kimi-k2" }], default_model_id: "moonshotai/kimi-k2",
      }]),
    });
    usePreferencesStore.setState({ gateSteeringThresholds: { soft: 3, form: 6, escape: 9 } });
    renderPage();

    expect(await screen.findByTestId("harness-defaults-provider-openrouter")).toBeVisible();
    expect(dropdownOptions(screen.getByTestId("provider-openrouter-default-model")).map((o) => o.value)).toContain("moonshotai/kimi-k2");
    expect(dropdownOptions(screen.getByTestId("default-harness")).map((o) => o.value)).toEqual(["anthropic", "openai", "openrouter"]);

    chooseDropdownValue(screen.getByTestId("claude-default-model"), "opus");
    chooseDropdownValue(screen.getByTestId("claude-default-permission"), "plan");
    chooseDropdownValue(screen.getByTestId("default-harness"), "openai");
    chooseDropdownValue(screen.getByTestId("codex-default-reasoning-effort"), "high");
    chooseDropdownValue(screen.getByTestId("codex-default-speed-tier"), "fast");
    chooseDropdownValue(screen.getByTestId("settings-thinking-indicator"), "assembler");
    const formInput = screen.getByTestId("settings-gate-steering-form");
    await user.clear(formInput);
    await user.type(formInput, "4");

    expect(useLocalChatDefaultsStore.getState().defaults).toEqual({
      anthropic: { modelId: "opus", permissionMode: "plan" },
      openai: { reasoningEffort: "high", speedTier: "fast" },
    });
    expect(useLocalChatDefaultsStore.getState().defaultProvider).toEqual({ id: "openai", harness: "codex" });
    expect(usePreferencesStore.getState()).toMatchObject({ thinkingIndicatorStyle: "assembler", gateSteeringThresholds: { soft: 3, form: 4, escape: 9 } });
  });

  it("navigates tree groups and configures appearance settings", async () => {
    const user = userEvent.setup();
    usePreferencesStore.setState({ accent: "orchid" });
    renderPage();

    const tree = screen.getByRole("navigation", { name: "Settings" });
    expect(within(tree).getByText("General")).toBeInTheDocument();
    Element.prototype.scrollIntoView = vi.fn();
    const sections = await within(tree).findByRole("list", { name: "Chat sections" });
    await user.click(await within(sections).findByRole("button", { name: "Gate chats" }));

    await user.click(screen.getByTestId("settings-nav-appearance"));
    chooseDropdownValue(screen.getByTestId("settings-theme"), "dark");
    await user.click(within(screen.getByRole("radiogroup", { name: "Accent" })).getByRole("radio", { name: "Cobalt" }));
    chooseDropdownValue(screen.getByLabelText("Text size"), "custom");
    fireEvent.change(screen.getByLabelText("Scale (%)"), { target: { value: "112" } });
    await user.click(screen.getByRole("button", { name: "Increase Scale (%)" }));
    await user.click(screen.getByRole("radio", { name: "Custom typefaces" }));
    await user.click(await screen.findByRole("button", { name: "Reading text" }));
    await user.type(screen.getByRole("combobox", { name: "Search installed fonts" }), "geor");
    await user.keyboard("{Enter}");

    expect(usePreferencesStore.getState()).toMatchObject({ theme: "dark", accent: "cobalt", textSize: 113, customTypefaces: { prose: "Georgia" } });
  });

  it("configures inline discussion, file links, code appearance, and diff options", async () => {
    const user = userEvent.setup();
    mockHarnesses.mockResolvedValue({ status: "ok", data: inlineDiscussionCatalog });
    renderPage();
    await user.click(screen.getByTestId("settings-nav-code-editor"));

    await waitFor(() => {
      expect(getDropdownOption(screen.getByLabelText("Inline discussion mode"), "Custom model")?.disabled).toBe(false);
    });
    chooseDropdownValue(screen.getByLabelText("Inline discussion mode"), "dedicated");
    chooseDropdownValue(screen.getByLabelText("Inline discussion provider"), "custom");
    chooseDropdownValue(screen.getByLabelText("Inline discussion reasoning effort"), "high");
    chooseDropdownValue(screen.getByLabelText("Inline discussion speed tier"), "fast");
    expect(usePreferencesStore.getState().inlineDiscussionPreference).toMatchObject({ mode: "dedicated", providerId: "custom", reasoningEffort: "high", speedTier: "fast" });

    chooseDropdownValue(screen.getByTestId("settings-external-editor"), "app:/Applications/Visual Studio Code.app");
    chooseDropdownValue(screen.getByRole("button", { name: "Inline code text" }), "info");
    chooseDropdownValue(screen.getByRole("button", { name: "Diff layout" }), "split");
    chooseDropdownValue(screen.getByRole("button", { name: "Diff line numbers" }), "off");
    expect(usePreferencesStore.getState()).toMatchObject({ externalEditor: "app:/Applications/Visual Studio Code.app", inlineCodeForeground: "info" });
    expect(usePreferencesStore.getState().diffPreferences).toMatchObject({ diffStyle: "split", lineNumbers: false });

    await user.click(screen.getByTestId("settings-inline-code-reset"));
    await user.click(screen.getByRole("button", { name: "Reset diff options" }));
    expect(usePreferencesStore.getState().diffPreferences).toEqual(DEFAULT_DIFF_PREFERENCES);
    expect(await screen.findByTestId("preview-code-snippet")).toHaveTextContent("export function greet");
    expect(await within(screen.getByRole("region", { name: "Diff preview" })).findByTestId("preview-patch-files")).toHaveTextContent("diff --git a/src/greet.ts");
  });

  it("preserves configured editor and reports discovery errors cleanly", async () => {
    usePreferencesStore.setState({
      externalEditor: "app:/Applications/Visual Studio Code.app",
      inlineDiscussionPreference: { mode: "dedicated", providerId: "removed", modelId: "stale" },
    });
    mockEditors.mockResolvedValue({ status: "error", error: { message: "Editor discovery failed" } });
    renderPage();
    fireEvent.click(screen.getByTestId("settings-nav-code-editor"));

    expect(await screen.findByTestId("settings-external-editor-error")).toHaveTextContent("Editor discovery failed");
    expect(getDropdownOption(screen.getByTestId("settings-external-editor"), "Configured editor (unavailable)")).not.toBeNull();
    expect(await screen.findByText(/Provider removed is unavailable or removed/)).toBeVisible();
  });

  it("counts an available release as an update and shows it", async () => {
    const user = userEvent.setup();
    mockUpdateStatus.mockResolvedValue({ status: "ok", data: updateStatus({ available: OFFER }) });
    renderPage();

    expect(await screen.findByTestId("settings-nav-updates-badge")).toHaveTextContent("1");
    await user.click(screen.getByTestId("settings-nav-updates"));
    expect(screen.getByTestId("settings-update-available")).toHaveTextContent("Vertebrae 0.4.0");
  });

  it("reviews local backend updates, adoption flow, recovery, and external notice", async () => {
    const user = userEvent.setup();
    const onApproveLocalBackendUpdate = vi.fn();
    const backendUpdate = {
      channel: "release" as const,
      currentImageRef: "ghcr.io/camonz/sacrum@sha256:0123456789abcdef0123456789abcdef",
      currentImageCreatedAt: "2026-08-20T00:00:00Z", version: "0.4.0", build: "backend-build",
      imageRef: "ghcr.io/camonz/sacrum@sha256:fedcba9876543210fedcba9876543210", generatedAt: "2026-08-21T00:00:00Z",
    };
    setBackend({
      management: "managed_local", configured: true, update: backendUpdate,
    });
    renderPage({ onApproveLocalBackendUpdate });

    await user.click(screen.getByTestId("settings-nav-updates"));
    await user.click(screen.getByTestId("settings-review-local-backend-update"));
    await user.click(screen.getByTestId("settings-review-local-backend-update-approve"));
    expect(onApproveLocalBackendUpdate).toHaveBeenCalledWith(backendUpdate);

    invokeMock
      .mockResolvedValueOnce({ status: "ready", backend_url: "http://127.0.0.1:4400", adoption_message: null })
      .mockResolvedValueOnce({
        management: "managed_local", configured: true, channel: "release", current_version: "0.4.0",
        current_build: "backend-build", current_image_ref: "current-image", current_generated_at: null,
        latest: null, available: false, adoption_message: null, diagnostic: null,
      });
    act(() => {
      setBackend({ management: "adoptable_legacy", configured: true });
    });
    await user.click(screen.getByTestId("settings-adopt-local-backend"));
    await user.click(screen.getByTestId("settings-adopt-local-backend-confirm"));
    expect(await screen.findByTestId("settings-backend-current-status")).toHaveTextContent("up to date");
    expect(screen.getByTestId("settings-local-backend-adoption-result")).toHaveTextContent("preserved");

    act(() => {
      setBackend({ management: "external", configured: true, currentVersion: "0.8.0" });
    });
    expect(screen.getByTestId("settings-backend-external")).toBeVisible();
  });

  describe("contextual code theme", () => {
    const originalMatchMedia = window.matchMedia;
    afterEach(() => { window.matchMedia = originalMatchMedia; });
    const mockOsDark = (dark: boolean) => {
      window.matchMedia = vi.fn().mockImplementation((query: string) => ({
        matches: query.includes("dark") ? dark : false, media: query, addEventListener: vi.fn(), removeEventListener: vi.fn(),
      }));
    };

    it.each([
      ["light", false, "light"], ["dark", false, "dark"], ["system", true, "dark"], ["system", false, "light"],
    ] as const)("with %s appearance and OS dark=%s lists only %s themes", async (theme, osDark, scheme) => {
      mockOsDark(osDark);
      usePreferencesStore.setState({ theme });
      const user = userEvent.setup();
      renderPage();
      await user.click(screen.getByTestId("settings-nav-code-editor"));
      const picker = screen.getByRole("button", { name: "Code theme" });
      expect(picker).toHaveAttribute("data-scheme", scheme);
      expect(dropdownOptionValues(picker)).toEqual(codeThemesFor(scheme).map((o) => o.name));
    });
  });
});
