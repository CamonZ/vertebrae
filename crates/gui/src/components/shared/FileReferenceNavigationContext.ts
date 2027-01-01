import { createContext } from "react";

export interface FileTarget {
  /** The checkout to open the file in; null for the first one that has it. */
  root: string | null;
  path: string;
  line: number | null;
  column: number | null;
  commit?: string;
}

export interface FileReferenceNavigation {
  /** Where files may be opened: the chat's checkout, then its project's main one. */
  checkouts: readonly string[];
  open: (target: FileTarget) => void;
}

export const FileReferenceNavigationContext =
  createContext<FileReferenceNavigation | null>(null);
