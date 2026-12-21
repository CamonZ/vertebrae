import type { PaletteScope } from "../components/CommandPalette/paletteModel";
import type { PaletteContextScope } from "../components/CommandPalette/paletteScopes";
import type { SwitcherProject } from "../components/ProjectSwitcher/projectSwitcherModel";

export type Overlay =
  | { kind: "none" }
  | { kind: "project_switcher" }
  | { kind: "chat_project"; choose: (project: SwitcherProject) => void }
  | {
      kind: "command_palette";
      scope: PaletteScope;
      contexts: readonly PaletteContextScope[];
    };
