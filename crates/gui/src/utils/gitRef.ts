/** A branch's name as people write it: `refs/remotes/origin/main` is `origin/main`. */
export const shortRef = (name: string) =>
  name.replace(/^refs\/(heads|remotes)\//, "");

/** Enough of a commit id to tell it apart, as Git prints it. */
export const shortSha = (sha: string) => sha.slice(0, 8);
