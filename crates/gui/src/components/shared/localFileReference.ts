export interface LocalFileReference {
  path: string;
  line: number | null;
  column: number | null;
}

const LOCATION_RE =
  /^(.*?)(?::L?(\d+)(?:-\d+)?(?::(\d+))?|#L(\d+)(?:-L?\d+)?(?:C(\d+))?)$/;

function normalizePath(value: string): string {
  return value.replace(/\\/g, "/").replace(/\/+/g, "/");
}

function isAbsolutePath(value: string): boolean {
  return value.startsWith("/") || /^[A-Za-z]:\//.test(value);
}

function isContainedPath(path: string, root: string): boolean {
  const normalizedPath = normalizePath(path).replace(/\/$/, "");
  const normalizedRoot = normalizePath(root).replace(/\/$/, "");
  if (!normalizedRoot || normalizedRoot === ".") return false;
  return (
    normalizedPath === normalizedRoot ||
    normalizedPath.startsWith(`${normalizedRoot}/`)
  );
}

function hasFileLikeName(path: string): boolean {
  const name = path.split("/").pop() ?? "";

  // Dotfiles need stronger syntax than a method/property access.
  if (/^\.[A-Za-z0-9_-]+(?:\.[A-Za-z0-9_-]+)*$/.test(name))
    return (
      /^(?:\.(?:env|gitignore|gitattributes|gitmodules|npmrc|nvmrc|editorconfig|prettierrc|eslintrc)(?:\.[A-Za-z0-9_-]+)?)$/.test(
        name
      ) || path.includes("/")
    );
  if (/[(){};=]/.test(name)) return false;
  if (/^[^./][^/]*\.[A-Za-z0-9_-]+$/.test(name)) return true;
  if (/^(Dockerfile|Makefile|Procfile|LICENSE|README(?:\.md)?)$/i.test(name)) {
    return true;
  }
  return path.includes("/") && /^[A-Za-z0-9_.-]+$/.test(name);
}

/** A local line anchor must not be mistaken for a URI scheme. */
export function isLocalFileLocation(value: string): boolean {
  const path = value.match(LOCATION_RE)?.[1];
  return Boolean(path && !path.includes(":") && hasFileLikeName(path));
}

/** Split a path from its line and column; null for a URL or an empty path. */
function parseLocation(value: string): LocalFileReference | null {
  const trimmed = value.trim();
  if (trimmed.includes("\0") || trimmed.includes("://")) return null;

  const location = LOCATION_RE.exec(trimmed);
  const path = (location?.[1] ?? trimmed).trim();
  if (!path || path.startsWith("~") || normalizePath(path).split("/").includes("..")) return null;

  const position = (digits: string | undefined) => {
    const parsed = Number(digits ?? "");
    return Number.isSafeInteger(parsed) && parsed > 0 ? parsed : null;
  };
  return {
    path,
    line: position(location?.[2] ?? location?.[4]),
    column: position(location?.[3] ?? location?.[5]),
  };
}

/** Parse a file reference that is known to belong to `projectRoot`. */
export function parseLocalFileReference(
  value: string,
  projectRoot: string
): LocalFileReference | null {
  const parsed = parseLocation(value);
  if (!parsed || !projectRoot.trim()) return null;

  const path = normalizePath(parsed.path);
  const contained = !isAbsolutePath(path) || isContainedPath(path, projectRoot);
  return contained && hasFileLikeName(path) ? parsed : null;
}

export interface FileDestination extends LocalFileReference {
  /** The checkout an absolute destination names, else null. */
  root: string | null;
}

/**
 * Parse the destination of a Markdown link that could name a file in one of
 * `checkouts`. Only reading the checkout can tell whether it does.
 */
export function parseFileDestination(
  destination: string,
  checkouts: readonly string[]
): FileDestination | null {
  let decoded: string;
  try {
    decoded = decodeURIComponent(destination);
  } catch {
    return null;
  }

  const parsed = parseLocation(decoded);
  if (!parsed) return null;

  const path = normalizePath(parsed.path).replace(/^(?:\.\/)+/, "");
  if (!isAbsolutePath(path)) {
    const inert = !path || path === "." || /^[#?]|^[a-z][a-z0-9+.-]*:/i.test(path);
    return inert ? null : { ...parsed, path, root: null };
  }

  const root = checkouts
    .filter((checkout) => isContainedPath(path, checkout) && path !== checkout)
    .sort((a, b) => b.length - a.length)
    .at(0);
  return root === undefined
    ? null
    : { ...parsed, root, path: path.slice(normalizePath(root).replace(/\/$/, "").length + 1) };
}
