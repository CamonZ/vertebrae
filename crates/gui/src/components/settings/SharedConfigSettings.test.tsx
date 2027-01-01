import { useUIStore } from "../../stores/uiStore";
import { withBuiltinProviders } from "../../test/localChatCatalog";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createMemoryRouter, RouterProvider, Link } from "react-router-dom";
import {
  SharedConfigSettings,
  type ConfigSection,
} from "./SharedConfigSettings";
import { SettingsPage } from "../../pages/SettingsPage";
import { commands, type SharedSettings } from "../../bindings";
import { chooseDropdownValue, getDropdownOption } from "../../test/dropdown";
import { updateStatus } from "../../test/updateStatus";

vi.mock("../../bindings", () => ({
  commands: {
    getSharedSettings: vi.fn(),
    saveSharedSettings: vi.fn(),
    getSupportedLocalChatHarnesses: vi.fn().mockResolvedValue({
      status: "error",
      error: { message: "Harness discovery unavailable" },
    }),
    updateStatus: vi.fn(() => Promise.resolve({ status: "ok", data: updateStatus() })),
    getLocalFileEditors: vi.fn().mockResolvedValue({ status: "ok", data: [] }),
    getVertebraeModel: vi.fn().mockResolvedValue({
      status: "ok",
      data: {
        status: { state: "not_downloaded" },
        local_path: null,
        actions: ["download", "choose_path"],
        size_bytes: 1_108_233_052,
      },
    }),
  },
  events: {
    localBackendProgressEvent: { listen: async () => () => {} },
    vertebraeModelSnapshot: { listen: async () => () => {} },
  },
}));

function SettingsPageWithQueries() {
  return (
    <QueryClientProvider client={new QueryClient()}>
      <SettingsPage />
    </QueryClientProvider>
  );
}

const settings: SharedSettings = {
  decision_model: {
    enabled: false,
    provider: "",
    model: "",
    harness: null,
    validation_error: null,
  },
  revision: "revision-1",
  path: "/test/config.toml",
  connection_url: "https://backend.example",
  has_connection_token: true,
  effective_connection_url: "https://override.example",
  connection_url_override: true,
  connection_token_override: false,
  typesafe_url: "",
  has_typesafe_key: true,
  typesafe_key_storage: "config",
  credential_warning: null,
  typesafe_endpoint_hidden: false,
  typesafe_key_override: false,
  typesafe_url_override: false,
  providers: [
    {
      id: "custom",
      harness: "codex",
      endpoint_hidden: false,
      endpoint: "http://localhost:8000",
      models: ["model-a"],
      default_model: "model-a",
      api_key_env: "CUSTOM_KEY",
      has_api_key: true,
      key_storage: "config",
      credential_override: true,
      environment_names: ["PRIVATE_KEY"],
      wire_api: "responses",
    },
  ],
  observability: {
    enabled: false,
    endpoint: "http://localhost:4318",
    protocol: "http/protobuf",
    signals: [],
    subsystems: [],
    level: "info",
    capture_message_content: false,
  },
};
const onDirty = vi.fn();
const onBusy = vi.fn();
function mount(section: ConfigSection) {
  const router = createMemoryRouter([
    {
      path: "/",
      element: (
        <>
          <SharedConfigSettings
            section={section}
            onDirty={onDirty}
            onBusy={onBusy}
          />
          <Link to="/away">Leave settings</Link>
        </>
      ),
    },
    { path: "/away", element: <p>Away</p> },
  ]);
  render(<RouterProvider router={router} />);
  return router;
}
beforeEach(() => {
  useUIStore.setState({ chrome: { ...useUIStore.getState().chrome, revision: 0 } });
  vi.clearAllMocks();
  vi.mocked(commands.getSharedSettings).mockResolvedValue({
    status: "ok",
    data: structuredClone(settings),
  });
  vi.mocked(commands.saveSharedSettings).mockResolvedValue({
    status: "ok",
    data: { ...structuredClone(settings), revision: "revision-2" },
  });
});
describe("shared configuration forms", () => {
  it.each([
    "providers",
    "connection",
    "observability",
    "decision_model",
  ] as const)(
    "renders only the %s pane and restores preferences when returning to Chat",
    async (section) => {
      const user = userEvent.setup();
      render(
        <RouterProvider
          router={createMemoryRouter([
            { path: "/", element: <SettingsPageWithQueries /> },
          ])}
        />
      );
      expect(screen.getByLabelText("Thinking indicator")).toBeVisible();
      await user.click(screen.getByTestId(`settings-nav-${section}`));
      expect(
        await screen.findByTestId(`shared-settings-${section}`)
      ).toBeVisible();
      expect(
        screen.queryByLabelText("Thinking indicator")
      ).not.toBeInTheDocument();
      expect(
        screen.queryByTestId("settings-external-editor")
      ).not.toBeInTheDocument();
      expect(screen.queryByTestId("settings-error")).not.toBeInTheDocument();
      await waitFor(() =>
        expect(screen.getByRole("button", { name: "Reload" })).toBeEnabled()
      );
      await user.click(screen.getByTestId("settings-nav-chat"));
      expect(await screen.findByLabelText("Thinking indicator")).toBeVisible();
      expect(
        screen.queryByTestId(`shared-settings-${section}`)
      ).not.toBeInTheDocument();
    }
  );

  it("saves the ACP executable and preserves each literal argument", async () => {
    const user = userEvent.setup();
    const connection = {
      name: "Review agent",
      executable: "/Applications/Agent Tools/agy",
      args: ["acp", "--name=two words", "$HOME; literal"],
    };
    vi.mocked(commands.saveSharedSettings).mockImplementation(
      async (_, edit) => {
        if (edit.section !== "acp_agent")
          throw new Error("Expected an ACP connection");
        return {
          status: "ok",
          data: {
            ...settings,
            acp_providers: [edit.settings],
            revision: "revision-2",
          },
        };
      }
    );

    mount("providers");
    const providers = await screen.findByRole("region", { name: "Providers" });
    const [addProvider, addAcpProvider] =
      within(providers).getAllByRole("button");
    expect(addProvider).toHaveAccessibleName("Add provider");
    expect(addAcpProvider).toHaveAccessibleName("Add ACP provider");
    await user.click(addProvider);
    expect(addProvider).toHaveAttribute("aria-pressed", "true");
    await user.click(addAcpProvider);
    expect(addAcpProvider).toHaveAttribute("aria-pressed", "true");
    expect(screen.getByRole("group", { name: "ACP providers" })).toBeVisible();
    expect(
      screen.getByRole("region", { name: "Connection details" })
    ).toHaveFocus();
    await user.type(screen.getByLabelText("Provider ID"), "review-agent");
    await user.type(screen.getByLabelText("Models"), "agent-model");
    await user.type(screen.getByLabelText("Provider name"), connection.name);
    await user.type(
      screen.getByLabelText("Agent executable"),
      connection.executable
    );
    for (const [index, arg] of ["unused", ...connection.args].entries()) {
      await user.click(screen.getByRole("button", { name: "Add argument" }));
      await user.type(screen.getByLabelText(`Argument ${index + 1}`), arg);
    }
    const firstArgument = screen.getByLabelText("Argument 1");
    const secondArgument = screen.getByLabelText("Argument 2");
    await user.click(screen.getByRole("button", { name: "Remove argument 1" }));
    expect(firstArgument).not.toBeInTheDocument();
    expect(screen.getByLabelText("Argument 1")).toBe(secondArgument);

    await user.click(screen.getByRole("button", { name: "Save changes" }));

    await waitFor(() => {
      expect(commands.saveSharedSettings).toHaveBeenCalledWith("revision-1", {
        section: "acp_agent",
        create: true,
        settings: {
          id: "review-agent",
          models: ["agent-model"],
          default_model: "",
          ...connection,
        },
      });
      expect(useUIStore.getState().chrome.revision).toBe(1);
    });
    expect(screen.getByLabelText("Argument 2")).toHaveValue("--name=two words");
    await user.click(screen.getByRole("button", { name: "Remove argument 1" }));
    await user.click(screen.getByRole("button", { name: "Discard" }));
    expect(screen.getByLabelText("Argument 1")).toHaveValue("acp");
    expect(screen.getByLabelText("Argument 3")).toHaveValue("$HOME; literal");
  });

  it("validates ACP model duplicates and listed defaults before saving", async () => {
    const user = userEvent.setup();
    mount("providers");
    await user.click(
      await screen.findByRole("button", { name: "Add ACP provider" })
    );
    await user.type(screen.getByLabelText("Provider ID"), "test-agent");
    await user.type(screen.getByLabelText("Provider name"), "Test agent");
    await user.type(screen.getByLabelText("Agent executable"), "/agent/test");
    const models = screen.getByLabelText("Models");
    const defaultModel = screen.getByLabelText("Default model");
    const save = screen.getByRole("button", { name: "Save changes" });

    await user.type(models, "first, first");
    expect(models).toHaveAccessibleDescription(/unique/);
    expect(save).toBeDisabled();
    await user.clear(models);
    await user.type(models, "first, second");
    await user.type(defaultModel, "agent-default");
    expect(defaultModel).toHaveAccessibleDescription(/in the model list/);
    expect(save).toBeDisabled();
    expect(commands.saveSharedSettings).not.toHaveBeenCalled();
    await user.clear(models);
    expect(save).toBeEnabled();
  });

  it("validates, preserves rejected drafts, and explicitly clears the ACP agent", async () => {
    const user = userEvent.setup();
    const first = {
      id: "first",
      name: "First agent",
      executable: "/agent/agy",
      args: ["acp"],
    };
    const second = {
      id: "second",
      name: "Second agent",
      executable: "/agent/vibe",
      args: [],
    };
    vi.mocked(commands.getSharedSettings).mockResolvedValue({
      status: "ok",
      data: { ...settings, acp_providers: [first, second] },
    });
    vi.mocked(commands.saveSharedSettings).mockResolvedValueOnce({
      status: "error",
      error: { message: "Settings changed on disk." },
    });
    mount("providers");
    await user.click(
      await screen.findByRole("button", { name: "First agent" })
    );
    const executable = screen.getByLabelText("Agent executable");
    await user.clear(executable);
    expect(executable).toHaveAttribute("aria-invalid", "true");
    await user.type(executable, "./relative");
    expect(executable).toHaveAccessibleDescription(/absolute executable path/);
    expect(screen.getByRole("button", { name: "Save changes" })).toBeDisabled();
    await user.clear(executable);
    await user.type(executable, "/new/agy");
    await user.click(screen.getByRole("button", { name: "Save changes" }));
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Settings changed on disk."
    );
    expect(executable).toHaveValue("/new/agy");
    expect(screen.getByLabelText("Argument 1")).toHaveValue("acp");
    await user.click(screen.getByRole("button", { name: "Remove provider" }));
    expect(
      screen.getByText(/Save changes to remove First agent/)
    ).toBeVisible();
    await user.click(screen.getByRole("button", { name: "Save changes" }));
    await waitFor(() =>
      expect(commands.saveSharedSettings).toHaveBeenLastCalledWith(
        "revision-1",
        {
          section: "remove_acp_agent",
          id: "first",
        }
      )
    );
  });

  it("saves a revisioned connection patch while keeping stored credentials", async () => {
    const user = userEvent.setup();
    mount("connection");
    const url = await screen.findByLabelText("Backend URL");
    expect(screen.getByText(/VTB_URL overrides/)).toHaveTextContent(
      "https://override.example"
    );
    await user.clear(url);
    await user.type(url, "https://new.example");
    await user.click(screen.getByRole("button", { name: "Save changes" }));
    await waitFor(() =>
      expect(commands.saveSharedSettings).toHaveBeenCalledWith("revision-1", {
        section: "connection",
        url: "https://new.example",
        token: { action: "keep" },
      })
    );
    expect(await screen.findByText(/Settings saved/)).toBeVisible();
    expect(
      screen.queryByLabelText("New backend token")
    ).not.toBeInTheDocument();
  });
  it("retains drafts after conflicts and confirms reload", async () => {
    vi.mocked(commands.saveSharedSettings).mockResolvedValue({
      status: "error",
      error: { message: "Configuration changed on disk. Reload." },
    });
    const user = userEvent.setup();
    mount("connection");
    const url = await screen.findByLabelText("Backend URL");
    await user.clear(url);
    await user.type(url, "https://draft.example");
    await user.click(screen.getByRole("button", { name: "Save changes" }));
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "changed on disk"
    );
    expect(url).toHaveValue("https://draft.example");
    await user.click(screen.getByRole("button", { name: "Reload" }));
    expect(commands.getSharedSettings).toHaveBeenCalledTimes(1);
    await user.click(screen.getByRole("button", { name: "Keep editing" }));
    expect(url).toHaveValue("https://draft.example");
  });
  it("blocks route navigation until a draft is discarded", async () => {
    const user = userEvent.setup();
    const router = mount("connection");
    await user.type(await screen.findByLabelText("Backend URL"), "/changed");
    await user.click(screen.getByRole("link", { name: "Leave settings" }));
    expect(await screen.findByRole("dialog")).toHaveTextContent(
      "Unsaved settings"
    );
    expect(router.state.location.pathname).toBe("/");
    await user.click(screen.getByRole("button", { name: "Discard and leave" }));
    expect(await screen.findByText("Away")).toBeVisible();
  });
  it("validates models and clears replacement secrets after a successful save", async () => {
    const user = userEvent.setup();
    mount("providers");
    await user.click(await screen.findByRole("button", { name: "custom" }));
    expect(screen.getByLabelText("Provider ID")).toBeDisabled();
    await user.clear(screen.getByLabelText("Model IDs"));
    expect(screen.getByRole("button", { name: "Save changes" })).toBeDisabled();
    expect(screen.getByRole("alert")).toHaveTextContent(
      "model IDs cannot be blank"
    );
    expect(screen.getByLabelText("Model IDs")).toHaveAttribute(
      "aria-invalid",
      "true"
    );
    await user.click(screen.getByRole("button", { name: "Discard" }));
    chooseDropdownValue(screen.getByLabelText("Provider API key"), "replace");
    await user.type(
      screen.getByLabelText("New provider api key"),
      "new-secret"
    );
    await user.click(screen.getByRole("button", { name: "Save changes" }));
    await waitFor(() =>
      expect(commands.saveSharedSettings).toHaveBeenCalledWith(
        "revision-1",
        expect.objectContaining({
          section: "provider",
          key: { action: "replace", value: "new-secret" },
        })
      )
    );
    await waitFor(() =>
      expect(
        screen.queryByLabelText("New provider api key")
      ).not.toBeInTheDocument()
    );
  });
  it("saves explicit telemetry and message capture selections", async () => {
    const user = userEvent.setup();
    mount("observability");
    await user.click(await screen.findByLabelText("Enable telemetry"));
    await user.click(screen.getByLabelText("Include message content"));
    await user.click(screen.getByLabelText("traces"));
    await user.click(screen.getByRole("button", { name: "Save changes" }));
    await waitFor(() =>
      expect(commands.saveSharedSettings).toHaveBeenCalledWith(
        "revision-1",
        expect.objectContaining({
          section: "observability",
          settings: expect.objectContaining({
            enabled: true,
            capture_message_content: true,
            signals: ["traces"],
          }),
        })
      )
    );
  });
  it("offers recovery from read errors without overwriting malformed files", async () => {
    vi.mocked(commands.getSharedSettings).mockResolvedValue({
      status: "error",
      error: { message: "Check config.toml syntax." },
    });
    const user = userEvent.setup();
    mount("connection");
    expect(await screen.findByRole("alert")).toHaveTextContent("syntax");
    expect(
      screen.queryByRole("button", { name: "Save changes" })
    ).not.toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Reload" }));
    expect(commands.getSharedSettings).toHaveBeenCalledTimes(2);
  });
  it("allows keyboard submission and coordinates duplicate saves", async () => {
    let finish!: (
      value: Awaited<ReturnType<typeof commands.saveSharedSettings>>
    ) => void;
    vi.mocked(commands.saveSharedSettings).mockReturnValue(
      new Promise((resolve) => {
        finish = resolve;
      })
    );
    const user = userEvent.setup();
    mount("connection");
    const url = await screen.findByLabelText("Backend URL");
    await user.type(url, "/changed{enter}");
    await waitFor(() =>
      expect(commands.saveSharedSettings).toHaveBeenCalledTimes(1)
    );
    expect(screen.getByRole("button", { name: "Save changes" })).toBeDisabled();
    finish({ status: "ok", data: structuredClone(settings) });
    expect(await screen.findByText(/Settings saved/)).toBeVisible();
  });
  it("keeps new sections usable when harness discovery fails and protects section changes", async () => {
    const user = userEvent.setup();
    render(
      <RouterProvider
        router={createMemoryRouter([{ path: "/", element: <SettingsPageWithQueries /> }])}
      />
    );
    await user.click(screen.getByTestId("settings-nav-connection"));
    const url = await screen.findByLabelText("Backend URL");
    await user.type(url, "/draft");
    await user.click(screen.getByTestId("settings-nav-appearance"));
    expect(await screen.findByRole("dialog")).toHaveTextContent(
      "Unsaved settings"
    );
    await user.click(screen.getByRole("button", { name: "Keep editing" }));
    expect(url).toHaveValue("https://backend.example/draft");
    await user.click(screen.getByTestId("settings-nav-appearance"));
    await user.click(
      screen.getByRole("button", { name: "Discard and switch" })
    );
    expect(
      await screen.findByRole("heading", { name: "Appearance", level: 1 })
    ).toBeVisible();
  });
  it("requires explicit replacement of a hidden endpoint rather than silently clearing it", async () => {
    vi.mocked(commands.getSharedSettings).mockResolvedValue({
      status: "ok",
      data: { ...structuredClone(settings), typesafe_endpoint_hidden: true },
    });
    const user = userEvent.setup();
    mount("providers");
    chooseDropdownValue(
      await screen.findByLabelText("TypeSafe API key"),
      "clear"
    );
    expect(screen.getByRole("button", { name: "Save changes" })).toBeDisabled();
    expect(screen.getByRole("alert")).toHaveTextContent(
      "safe replacement endpoint"
    );
    await user.type(
      screen.getByLabelText("System One endpoint"),
      "https://api.example/systemone"
    );
    expect(screen.getByRole("button", { name: "Save changes" })).toBeEnabled();
  });
  it("offers direct API-key entry and stores the replacement without reading it back", async () => {
    const empty = {
      ...structuredClone(settings),
      has_typesafe_key: false,
      typesafe_key_storage: "none",
    };
    vi.mocked(commands.getSharedSettings).mockResolvedValue({
      status: "ok",
      data: empty,
    });
    vi.mocked(commands.saveSharedSettings).mockResolvedValue({
      status: "ok",
      data: {
        ...empty,
        revision: "new",
        has_typesafe_key: true,
        typesafe_key_storage: "os",
      },
    });
    const user = userEvent.setup();
    mount("providers");
    const key = await screen.findByLabelText("New typesafe api key");
    expect(key).toHaveAttribute("type", "password");
    await user.type(key, "test-api-key");
    await user.click(screen.getByRole("button", { name: "Save changes" }));
    await waitFor(() =>
      expect(commands.saveSharedSettings).toHaveBeenCalledWith("revision-1", {
        section: "typesafe",
        url: "",
        key: { action: "replace", value: "test-api-key" },
      })
    );
    expect(
      await screen.findByText(/Uses the OS credential store/)
    ).toBeVisible();
    expect(
      screen.queryByLabelText("New typesafe api key")
    ).not.toBeInTheDocument();
  });
  it("moves legacy keys to the OS store without exposing them in the form", async () => {
    const user = userEvent.setup();
    mount("providers");
    chooseDropdownValue(
      await screen.findByLabelText("TypeSafe API key"),
      "migrate"
    );
    expect(
      screen.queryByLabelText("New typesafe api key")
    ).not.toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Save changes" }));
    await waitFor(() =>
      expect(commands.saveSharedSettings).toHaveBeenCalledWith("revision-1", {
        section: "typesafe",
        url: "",
        key: { action: "migrate" },
      })
    );
  });
  it("retains entered keys when the OS store is locked and displays cleanup warnings after saving", async () => {
    const user = userEvent.setup();
    mount("providers");
    chooseDropdownValue(
      await screen.findByLabelText("TypeSafe API key"),
      "replace"
    );
    await user.type(screen.getByLabelText("New typesafe api key"), "retry-key");
    vi.mocked(commands.saveSharedSettings).mockResolvedValueOnce({
      status: "error",
      error: { message: "OS credential store is locked. Unlock it and retry." },
    });
    await user.click(screen.getByRole("button", { name: "Save changes" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("locked");
    expect(screen.getByRole("alert")).not.toHaveTextContent("retry-key");
    expect(screen.getByLabelText("New typesafe api key")).toHaveValue(
      "retry-key"
    );
    vi.mocked(commands.saveSharedSettings).mockResolvedValueOnce({
      status: "ok",
      data: {
        ...structuredClone(settings),
        credential_warning: "Previous OS credential could not be removed.",
      },
    });
    await user.click(screen.getByRole("button", { name: "Save changes" }));
    expect(
      await screen.findByText("Previous OS credential could not be removed.")
    ).toBeVisible();
  });
  it("refreshes provider pickers only after a confirmed save and shows live-apply feedback", async () => {
    const user = userEvent.setup();
    mount("providers");
    chooseDropdownValue(
      await screen.findByLabelText("TypeSafe API key"),
      "replace"
    );
    await user.type(screen.getByLabelText("New typesafe api key"), "new-key");
    vi.mocked(commands.saveSharedSettings).mockResolvedValueOnce({
      status: "error",
      error: { message: "Save failed" },
    });
    await user.click(screen.getByRole("button", { name: "Save changes" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Save failed");
    expect(useUIStore.getState().chrome.revision).toBe(0);
    await user.click(screen.getByRole("button", { name: "Save changes" }));
    expect(
      await screen.findByText(
        "Settings saved. Applies to new sessions and requests."
      )
    ).toBeVisible();
    expect(useUIStore.getState().chrome.revision).toBe(1);
    expect(
      screen.queryByText(/Saved provider changes take effect after restarting/)
    ).not.toBeInTheDocument();
  });
});

describe("decision model configuration", () => {
  it("uses the existing harness catalog for built-in model choices", async () => {
    vi.mocked(commands.getSupportedLocalChatHarnesses).mockResolvedValueOnce({
      status: "ok",
      data: withBuiltinProviders({
        default_harness: "codex",
        harnesses: [
          {
            harness: "codex",
            available: false,
            unavailable_reason: "Codex is not installed",
            default_model_id: "gpt-5",
            models: [
              { id: "default", label: "Default" },
              { id: "gpt-5", label: "GPT-5" },
            ],
          },
        ],
      }),
    });
    mount("decision_model");
    chooseDropdownValue(
      await screen.findByLabelText("Decision provider"),
      "openai"
    );
    await waitFor(() =>
      expect(
        getDropdownOption(screen.getByLabelText("Decision model"), "GPT-5")
      ).not.toBeNull()
    );
    expect(
      getDropdownOption(screen.getByLabelText("Decision model"), "Default")
    ).toBeNull();
    expect(screen.getByText("Codex is not installed")).toBeVisible();
    chooseDropdownValue(screen.getByLabelText("Decision model"), "gpt-5");
    expect(screen.getByLabelText("Decision model")).toHaveAttribute(
      "data-value",
      "gpt-5"
    );
  });

  it("saves a configured provider/model independently of chat defaults", async () => {
    const user = userEvent.setup();
    const defaults = localStorage.getItem(
      "vertebrae.local-chat-provider-defaults.v2"
    );
    const saved = structuredClone(settings);
    saved.decision_model = {
      enabled: true,
      provider: "custom",
      model: "model-a",
      harness: "codex",
      validation_error: null,
    };
    vi.mocked(commands.saveSharedSettings).mockResolvedValue({
      status: "ok",
      data: saved,
    });
    mount("decision_model");
    await screen.findByLabelText("Decision model status");
    chooseDropdownValue(
      screen.getByLabelText("Decision model status"),
      "enabled"
    );
    expect(screen.getByRole("button", { name: "Save changes" })).toBeDisabled();
    chooseDropdownValue(screen.getByLabelText("Decision provider"), "custom");
    chooseDropdownValue(screen.getByLabelText("Decision model"), "model-a");
    await user.click(screen.getByRole("button", { name: "Save changes" }));
    await waitFor(() =>
      expect(commands.saveSharedSettings).toHaveBeenCalledWith("revision-1", {
        section: "decision_model",
        enabled: true,
        provider: "custom",
        model: "model-a",
      })
    );
    expect(
      await screen.findByText(
        "Settings saved. Applies to new sessions and requests."
      )
    ).toBeVisible();
    expect(
      localStorage.getItem("vertebrae.local-chat-provider-defaults.v2")
    ).toBe(defaults);
    expect(
      screen.queryByLabelText("New provider api key")
    ).not.toBeInTheDocument();
    chooseDropdownValue(screen.getByLabelText("Decision provider"), "openai");
    expect(screen.getByLabelText("Decision model")).toHaveValue("");
  });

  it("selects a model from a named ACP provider for decisions", async () => {
    const configured = {
      ...settings,
      acp_providers: [
        {
          id: "gemini-neon",
          name: "Gemini Neon",
          executable: "neon",
          args: [],
          models: ["selected-model"],
        },
      ],
    };
    vi.mocked(commands.getSharedSettings).mockResolvedValue({
      status: "ok",
      data: configured,
    });
    mount("decision_model");
    chooseDropdownValue(
      await screen.findByLabelText("Decision provider"),
      "gemini-neon"
    );
    chooseDropdownValue(
      screen.getByLabelText("Decision model"),
      "selected-model"
    );
    expect(screen.getByLabelText("Decision model")).toHaveAttribute(
      "data-value",
      "selected-model"
    );
  });

  it("retains stale selections and allows disabling the optional role", async () => {
    const stale = structuredClone(settings);
    stale.decision_model = {
      enabled: true,
      provider: "removed",
      model: "old-model",
      harness: null,
      validation_error: "Provider is no longer configured.",
    };
    vi.mocked(commands.getSharedSettings).mockResolvedValue({
      status: "ok",
      data: stale,
    });
    const user = userEvent.setup();
    mount("decision_model");
    expect(await screen.findByLabelText("Decision provider")).toHaveAttribute(
      "data-value",
      "removed"
    );
    expect(screen.getByLabelText("Decision model")).toHaveValue("old-model");
    expect(screen.getByText("Provider is no longer configured.")).toBeVisible();
    chooseDropdownValue(
      screen.getByLabelText("Decision model status"),
      "disabled"
    );
    await user.click(screen.getByRole("button", { name: "Save changes" }));
    await waitFor(() =>
      expect(commands.saveSharedSettings).toHaveBeenCalledWith("revision-1", {
        section: "decision_model",
        enabled: false,
        provider: "removed",
        model: "old-model",
      })
    );
  });
});
