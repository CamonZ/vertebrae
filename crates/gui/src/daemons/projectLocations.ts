import type {
  Daemon,
  DaemonErrorKind,
  EnrolledLocation,
  ProjectCheckout,
  ProjectLocations,
  ReportedRevision,
  Standing,
} from "../bindings";
import type { BadgeIntent } from "../components/atoms/Badge";
import { formatAgo } from "../utils/formatRelative";
import { daemonActionErrorMessage, isAmbiguousDaemonError } from "./errors";

export interface ProjectHere {
  id: string;
  name: string;
  requiresApproval: boolean;
  /** Null when the location has neither a checkout nor a decision of the owner. */
  checkout: ProjectCheckout | null;
  /** The commit this location reported last, if any. */
  reported: ReportedRevision | null;
  /** The other locations that have the project, with its standing there. */
  elsewhere: string[];
}

/** What the location found by itself, what the owner blocked, and the rest. */
export interface ProjectGroups {
  found: ProjectHere[];
  blocked: ProjectHere[];
  absent: ProjectHere[];
}

interface StandingView {
  label: string;
  intent: BadgeIntent;
  /** What it means for the user; null when the label says it all. */
  explanation: (project: FoundProject) => string | null;
}

type FoundProject = ProjectHere & { checkout: ProjectCheckout };

export const NO_CLONING =
  "Vertebrae does not clone repositories. Clone it on that machine under a folder added with vtb checkout root add, or run vtb init in an existing copy.";

export const STANDING: Record<Standing, StandingView> = {
  available: {
    label: "Available",
    intent: "success",
    explanation: ({ checkout }) =>
      checkout.policy === "undecided"
        ? "Runs at any connected location. Allow it to also open its work from here."
        : null,
  },
  blocked: {
    label: "Blocked",
    intent: "neutral",
    explanation: ({ requiresApproval }) =>
      requiresApproval
        ? "You blocked new work here. Finding a checkout does not change that."
        : "You blocked it, but this project accepts any connected location, so Sacrum may still send work here.",
  },
  needs_approval: {
    label: "Needs your OK",
    intent: "accent",
    explanation: () =>
      "A checkout was found, but this project only runs where you allow it.",
  },
  no_checkout: {
    label: "No checkout",
    intent: "warning",
    explanation: () => `This location found no checkout. ${NO_CLONING}`,
  },
  checkout_unusable: {
    label: "Checkout unusable",
    intent: "error",
    explanation: () =>
      "Work cannot start from the checkout. Repair it on that machine, or run vtb init in another copy.",
  },
  awaiting_report: {
    label: "Waiting for report",
    intent: "info",
    explanation: () => "Waiting for this location to check its files.",
  },
  offline: { label: "Offline", intent: "warning", explanation: () => null },
};

function midSentence(label: string): string {
  return label.charAt(0).toLowerCase() + label.slice(1);
}

export function explainStanding(project: ProjectHere): string | null {
  const { checkout } = project;
  return (
    checkout && STANDING[checkout.standing].explanation({ ...project, checkout })
  );
}

/**
 * When the location last saw and checked the files; empty without reports. A
 * reported commit already shows the age of the check.
 */
export function checkoutAges({ checkout, reported }: ProjectHere, now: Date): string {
  return [
    checkout?.discovered_at && `Checkout found ${formatAgo(checkout.discovered_at, now)}.`,
    !reported && checkout?.reported_at && `Checked ${formatAgo(checkout.reported_at, now)}.`,
  ]
    .filter(Boolean)
    .join(" ");
}

/** Sacrum keeps the figures to itself, but every report renews them. */
export function explainReport(location: EnrolledLocation, now: Date): string {
  if (!location.online) return "Not connected, so nothing starts here.";
  if (!location.last_reported_at) return "No report yet.";

  return `Last report, including free resources, ${formatAgo(location.last_reported_at, now)}.`;
}

export function locationOfDaemon(
  known: ProjectLocations,
  daemonId: Daemon["id"]
): EnrolledLocation | null {
  return (
    known.locations.find((location) => location.daemon_id === daemonId) ?? null
  );
}

/** Every project, by name, as seen from one location. */
export function projectsAt(
  known: ProjectLocations,
  locationId: EnrolledLocation["id"]
): ProjectGroups {
  const names = new Map(
    known.locations.map((location) => [location.id, location.name])
  );
  const projects = known.projects
    .map((project): ProjectHere => ({
      id: project.id,
      name: project.name,
      requiresApproval: project.requires_approval,
      checkout:
        project.checkouts.find((entry) => entry.location_id === locationId) ??
        null,
      reported:
        project.locations.find((entry) => entry.location_id === locationId)
          ?.reported ?? null,
      elsewhere: project.checkouts
        .filter((entry) => entry.location_id !== locationId)
        .map(
          (entry) =>
            `${names.get(entry.location_id) ?? entry.location_id} (${midSentence(STANDING[entry.standing].label)})`
        ),
    }))
    .sort((a, b) => a.name.localeCompare(b.name) || a.id.localeCompare(b.id));

  const isBlocked = ({ checkout }: ProjectHere) => checkout?.policy === "denied";
  return {
    found: projects.filter((each) => each.checkout && !isBlocked(each)),
    blocked: projects.filter(isBlocked),
    absent: projects.filter((each) => !each.checkout),
  };
}

/** For example "2/3 ready"; null when the location has no project to work on. */
export function formatProjectReadiness(
  known: ProjectLocations,
  daemonId: Daemon["id"]
): string | null {
  const location = locationOfDaemon(known, daemonId);
  if (!location) return null;

  const { found } = projectsAt(known, location.id);
  if (found.length === 0) return null;

  const ready = found.filter(
    ({ checkout }) => checkout?.standing === "available"
  ).length;
  return `${String(ready)}/${String(found.length)} ready`;
}

export function projectLocationErrorMessage(
  kind: DaemonErrorKind | null,
  message: string
): string {
  if (isAmbiguousDaemonError(kind)) {
    return "Sacrum did not confirm this change. Check the project's state and try again.";
  }
  return `Not changed. ${daemonActionErrorMessage(kind, message)}`;
}
