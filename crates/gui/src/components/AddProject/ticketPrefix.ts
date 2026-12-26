import type { BackendProject } from "../../bindings";

const MAX_LENGTH = 10;
const VALID_PREFIX = /^[A-Z][A-Z0-9]{0,9}$/;

const withoutLeadingDigits = (text: string) => text.replace(/^[0-9]+/, "");

export function suggestPrefix(name: string): string {
  const words = name
    .normalize("NFD")
    .replace(/\p{M}/gu, "")
    .toUpperCase()
    .split(/[^A-Z0-9]+/)
    .filter(Boolean);

  if (words.length === 1) return withoutLeadingDigits(words[0] ?? "").slice(0, 3);

  const initials = words.map((word) => word.charAt(0)).join("");
  return withoutLeadingDigits(initials).slice(0, MAX_LENGTH);
}

export function normalizePrefix(typed: string): string {
  return typed.trim().toUpperCase();
}

export function prefixProblem(prefix: string): string | undefined {
  if (prefix === "" || VALID_PREFIX.test(prefix)) return undefined;

  return "Use 1 to 10 letters or digits, starting with a letter.";
}

const BACKEND_PREFIX_ERROR =
  /\b(invalid key prefix|key prefix is immutable|key_prefix|keyPrefix)\b/i;

export function backendPrefixError(message: string | null | undefined): string | undefined {
  if (!message) return undefined;
  return BACKEND_PREFIX_ERROR.test(message) ? message : undefined;
}

export function prefixFieldError(prefix: string, serverError: string | null | undefined) {
  const local = prefixProblem(prefix);
  const remote = backendPrefixError(serverError);
  return {
    error: local ?? remote,
    errorRole: local === undefined && remote !== undefined ? ("alert" as const) : undefined,
    isRemote: remote !== undefined,
  };
}

export function prefixHelp(prefix: string, existing: BackendProject | undefined): string {
  const examples = `${prefix}-1, ${prefix}-2, …`;

  if (existing?.key_prefix) return `This project already numbers its tickets ${examples}`;

  if (prefix === "") {
    return existing
      ? "Optional. Setting a prefix numbers the tickets this project already has."
      : "Optional. Without a prefix, tickets keep their generated IDs.";
  }

  return existing
    ? `The tickets this project already has will be numbered ${examples} You can’t change this later.`
    : `Tickets will be numbered ${examples} You can’t change this once the first ticket exists.`;
}
