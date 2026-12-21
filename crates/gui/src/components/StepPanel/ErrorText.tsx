import type { ReactNode } from "react";

interface ErrorTextProps {
  id?: string | undefined;
  role?: "alert";
  children: ReactNode;
}

export function ErrorText({ children, ...attributes }: ErrorTextProps) {
  return <p {...attributes} data-field-error="" className="text-meta text-[var(--color-err)]">{children}</p>;
}
