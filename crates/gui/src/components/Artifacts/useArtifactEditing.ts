import { useEffect, useState } from "react";
import type { Artifact } from "../../bindings";
import { errorMessage } from "../../query";
import {
  useProjectQueryTarget,
  type ProjectTarget,
} from "../../query/projectTarget";
import { useUIStore } from "../../stores/uiStore";
import { artifactFormat, sourceProblem } from "./artifactFormat";
import { saveArtifact, type ArtifactSubject } from "./artifactSave";
import { problemText, type SourceProblem } from "./jsonSyntax";

export type ArtifactMode = "view" | "edit";

type Leave = "view" | "navigate";

function saveBlocker(
  saved: Artifact | null,
  filename: string,
  problem: SourceProblem | null
): string | null {
  if (!saved && filename.trim() === "")
    return "Name the artifact before saving it.";

  return problem && problemText(problem);
}

function changed(
  saved: Artifact | null,
  filename: string,
  body: string,
  baseline: string
): boolean {
  if (saved) return body !== baseline;

  return filename.trim() !== "" || body !== "";
}

function pendingLeave(
  leavingToView: boolean,
  navigating: boolean
): Leave | null {
  if (leavingToView) return "view";

  return navigating ? "navigate" : null;
}

export function useArtifactEditing(
  subject: ArtifactSubject,
  target: ProjectTarget
) {
  const { scope } = useProjectQueryTarget(target);
  const saved = subject.kind === "file" ? subject.artifact : null;

  const [mode, setMode] = useState<ArtifactMode>(saved ? "view" : "edit");
  const [filename, setFilename] = useState(saved?.filename ?? "");
  const [baseline, setBaseline] = useState(saved?.body ?? "");
  const [body, setBody] = useState(baseline);
  const [revision, setRevision] = useState(0);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [leavingToView, setLeavingToView] = useState(false);

  const navigating = useUIStore(
    (state) => state.project.artifactLeave !== null
  );
  const setArtifactDirty = useUIStore((state) => state.setArtifactDirty);

  const format = artifactFormat({ filename, metadata: saved?.metadata });
  const problem = sourceProblem(format, body);
  const blocker = saveBlocker(saved, filename, problem);
  const dirty = mode === "edit" && changed(saved, filename, body, baseline);
  const leave = pendingLeave(leavingToView, navigating);

  useEffect(() => {
    setArtifactDirty(dirty);
  }, [dirty, setArtifactDirty]);

  useEffect(
    () => () => {
      setArtifactDirty(false);
    },
    [setArtifactDirty]
  );

  const restart = (next: string) => {
    setBaseline(next);
    setBody(next);
    setError(null);
    setRevision((current) => current + 1);
  };

  const changeMode = (next: ArtifactMode) => {
    if (next === mode) return;

    if (next === "edit") {
      restart(saved?.body ?? "");
      setMode("edit");
    } else if (dirty) {
      setLeavingToView(true);
    } else {
      setMode("view");
    }
  };

  const save = async (): Promise<Artifact | null> => {
    if (blocker || !scope || saving) return null;

    setSaving(true);
    setError(null);

    try {
      const result = await saveArtifact(subject, filename, body, scope);
      setBaseline(body);
      return result;
    } catch (cause) {
      setError(errorMessage(cause));
      return null;
    } finally {
      setSaving(false);
    }
  };

  const finishLeave = () => {
    if (leave === "view") {
      setLeavingToView(false);
      setMode("view");
    } else {
      useUIStore.getState().confirmArtifactLeave();
    }
  };

  const saveAndLeave = async () => {
    if (await save()) finishLeave();
  };

  const discardAndLeave = () => {
    restart(baseline);
    finishLeave();
  };

  const stayAndEdit = () => {
    if (leave === "view") setLeavingToView(false);
    else useUIStore.getState().cancelArtifactLeave();
  };

  return {
    mode,
    changeMode,
    filename,
    setFilename,
    body,
    setBody,
    revision,
    format,
    problem,
    blocker,
    dirty,
    saving,
    error,
    save,
    leave,
    saveAndLeave,
    discardAndLeave,
    stayAndEdit,
  };
}

export type ArtifactEditing = ReturnType<typeof useArtifactEditing>;

export async function saveFromPanel(
  subject: ArtifactSubject,
  editing: ArtifactEditing,
  target: ProjectTarget
) {
  const saved = await editing.save();
  if (!saved || subject.kind !== "draft") return;

  const store = useUIStore.getState();
  store.setArtifactDirty(false);
  store.openArtifact(saved.id, target);
}
