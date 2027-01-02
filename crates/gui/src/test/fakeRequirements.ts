import type {
  DaemonCommandError,
  Enforcement,
  PlacementPolicy,
  ProjectRepository,
  RepositoryChange,
  RequirementsDraft,
  RequirementsPreview,
} from "../bindings";

export const NOTHING: PlacementPolicy = { repository_ids: [], requirements: [], resources: [] };
/** One machine, Studio. The daemon's own tests cover how it is compared. */
const initial = () => ({
  enforcement: { locations: false, capabilities: false } as Enforcement,
  policy: null as PlacementPolicy | null,
  additions: null as PlacementPolicy | null,
  repositories: [] as ProjectRepository[],
  online: true,
  readError: null as DaemonCommandError | null,
  previewError: null as DaemonCommandError | null,
  saveError: null as DaemonCommandError | null,
  enforcementError: null as string | null,
  saved: [] as RequirementsDraft[],
  changes: [] as RepositoryChange[],
});

export const sacrum = initial();

export function resetSacrum(change: Partial<typeof sacrum> = {}) {
  Object.assign(sacrum, initial(), change);
}

function preview(draft: RequirementsDraft): RequirementsPreview {
  const enforcement = draft.kind === "project" ? draft.enforcement : sacrum.enforcement;
  const name = (policy: PlacementPolicy | null) => [
    ...(policy?.requirements ?? []).map(({ any_of }) =>
      any_of.map((each) => `${each.kind}:${each.name}${each.minimum_version ? ` >=${each.minimum_version}` : ""}`).join(" or ")
    ),
    ...(policy?.resources ?? []).map((each) => `${each.name}:${String(each.amount)}`),
  ];
  const before = name(draft.kind === "project" ? sacrum.policy : sacrum.additions);
  const after = name(draft.kind === "project" ? draft.policy : draft.additions);

  return {
    enforcement_before: sacrum.enforcement,
    enforcement,
    added: after.filter((line) => !before.includes(line)),
    removed: before.filter((line) => !after.includes(line)),
    inherited: draft.kind === "task" ? name(sacrum.policy) : [],
    machines: [{
      daemon_id: "studio",
      name: "Studio",
      last_reported_at: null,
      eligible: sacrum.online,
      considered: true,
      obstacles: sacrum.online ? [] : [{ kind: "offline" }],
      unmet: [],
      unreported: [],
    }],
    warnings: sacrum.online ? [] : [{ kind: "no_eligible_machine" }],
  };
}

const answer = (data: object, error: DaemonCommandError | null = null) =>
  Promise.resolve(error ? { status: "error", error } : { status: "ok", data: { connection_id: "identity-a", ...data } });

export const commands = {
  getSacrumConnectionIdentity: () => Promise.resolve({ status: "ok", data: "identity-a" }),
  getProjectPlacement: (_: string, project_id: string) => {
    const { enforcement, repositories, policy } = sacrum;
    return answer({ placement: { project_id, enforcement, repositories, policy } }, sacrum.readError);
  },
  getTaskPlacementPolicy: () => answer({ policy: { additions: sacrum.additions, effective: null } }),
  previewRequirements: (_: string, draft: RequirementsDraft) => answer({ preview: preview(draft) }, sacrum.previewError),
  saveRequirements: (_: string, draft: RequirementsDraft) => {
    sacrum.saved.push(draft);
    if (sacrum.saveError) return answer({}, sacrum.saveError);

    if (draft.kind === "task") sacrum.additions = draft.additions;
    else {
      sacrum.policy = draft.policy;
      if (!sacrum.enforcementError) sacrum.enforcement = draft.enforcement;
    }
    return answer({ saved: { enforcement_error: sacrum.enforcementError } });
  },
  changeProjectRepository: (_: string, change: RepositoryChange) => {
    sacrum.changes.push(change);
    if (change.kind !== "declare") throw new Error("only declares");
    const repository = { id: change.name, project_id: change.project_id, name: change.name, origin: "example.com/x", locations: [] };
    sacrum.repositories = [...sacrum.repositories, repository];
    return answer({ repository });
  },
};
