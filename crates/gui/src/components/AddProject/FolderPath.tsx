import { Fragment } from "react";
import { homeRelativePath } from "../ProjectSwitcher/projectSwitcherModel";

export function FolderPath({ path, home }: { path: string; home: string | null }) {
  const [root, ...folders] = homeRelativePath(path, home).split("/");

  return (
    <span
      title={path}
      className="min-w-0 break-words font-mono text-secondary text-[var(--color-fg)]"
      data-testid="add-project-path"
    >
      {root}
      {folders.map((folder, index) => (
        <Fragment key={index}>/<wbr />{folder}</Fragment>
      ))}
    </span>
  );
}
