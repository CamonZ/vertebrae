import type { ProjectNumbering } from "../../bindings";
import { prefixHelp, prefixProblem, suggestPrefix } from "../AddProject/ticketPrefix";

export type PrefixChange = "save" | "confirm" | "none";

export const isPrefixLocked = ({ key_prefix, ticket_count }: ProjectNumbering) =>
  key_prefix !== null && ticket_count > 0;

export function shownPrefix(numbering: ProjectNumbering, typed: string | null, slug: string): string {
  if (isPrefixLocked(numbering)) return numbering.key_prefix ?? "";

  return typed ?? numbering.key_prefix ?? suggestPrefix(slug);
}

export function prefixChange(numbering: ProjectNumbering, prefix: string): PrefixChange {
  const normalized = prefix === "" ? null : prefix;
  if (isPrefixLocked(numbering) || normalized === numbering.key_prefix || prefixProblem(prefix)) {
    return "none";
  }

  return numbering.ticket_count > 0 ? "confirm" : "save";
}

export const ticketCount = (count: number) => (count === 1 ? "1 ticket" : `${String(count)} tickets`);

export function numberedKeys(prefix: string, count: number): string {
  return count === 1 ? `${prefix}-1` : `${prefix}-1 to ${prefix}-${String(count)}`;
}

export function numberingHelp(numbering: ProjectNumbering, prefix: string): string {
  const { key_prefix, ticket_count } = numbering;

  if (isPrefixLocked(numbering)) {
    return `Tickets are numbered ${prefix}-1, ${prefix}-2, … The prefix can’t change now that the project has tickets.`;
  }

  if (prefix === "") {
    return key_prefix
      ? "Leave blank to clear the current prefix. Tickets keep their generated IDs."
      : "Without a prefix, tickets keep their generated IDs.";
  }

  return ticket_count > 0
    ? `Saving numbers the ${ticketCount(ticket_count)} this project already has. You can’t change the prefix afterwards.`
    : prefixHelp(prefix, undefined);
}
