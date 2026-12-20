import { useState } from "react";
import { commands, type ProjectScope, type Section } from "../../bindings";
import { errorMessage, unwrapCommand, updateTaskSectionsInQueryCache } from "../../query";
import type { SectionKind } from "./sectionsModel";

export interface RemovedSection {
  kind: SectionKind;
  content: string;
}

export interface SectionEdits {
  error: string | null;
  removed: RemovedSection | null;
  add: (kind: SectionKind, content: string) => Promise<void>;
  save: (kind: SectionKind, section: Section | null, content: string) => Promise<void>;
  remove: (kind: SectionKind, section: Section) => void;
  toggle: (section: Section) => void;
  move: (kind: SectionKind, ordinals: [number, number]) => void;
  undoRemove: () => void;
  forgetRemoved: () => void;
}

export function useSectionEdits(scope: ProjectScope, taskId: string, reconcile: () => void): SectionEdits {
  const [error, setError] = useState<string | null>(null);
  const [removed, setRemoved] = useState<RemovedSection | null>(null);

  const cache = (section: Section, action: "upsert" | "remove") => {
    updateTaskSectionsInQueryCache(taskId, section, action, scope);
  };

  const report = (work: () => Promise<void>) => {
    setError(null);
    work().catch((cause: unknown) => { setError(errorMessage(cause)); });
  };

  const add = async (kind: SectionKind, content: string) => {
    cache(await unwrapCommand(commands.addSection(scope, taskId, kind.type, content)), "upsert");
  };

  const remove = (kind: SectionKind, section: Section) => {
    report(async () => {
      const gone = await unwrapCommand(commands.removeSection(scope, taskId, kind.type, section.order ?? 0));

      cache(gone, "remove");
      setRemoved({ kind, content: section.content });
      reconcile();
    });
  };

  const save = async (kind: SectionKind, section: Section | null, content: string) => {
    if (section === null) {
      if (content) await add(kind, content);
      return;
    }

    if (!content) {
      remove(kind, section);
      return;
    }

    cache(await unwrapCommand(commands.editSection(scope, taskId, kind.type, section.order ?? 0, content)), "upsert");
  };

  const toggle = (section: Section) => {
    report(async () => {
      cache(await unwrapCommand(commands.toggleSectionDone(scope, taskId, section.type, section.order ?? 0)), "upsert");
    });
  };

  const move = (kind: SectionKind, ordinals: [number, number]) => {
    report(async () => {
      await unwrapCommand(commands.swapSections(scope, taskId, kind.type, ordinals));
      reconcile();
    });
  };

  const undoRemove = () => {
    if (!removed) return;

    setRemoved(null);
    report(() => add(removed.kind, removed.content));
  };

  return {
    error,
    removed,
    add,
    save,
    remove,
    toggle,
    move,
    undoRemove,
    forgetRemoved: () => { setRemoved(null); },
  };
}
