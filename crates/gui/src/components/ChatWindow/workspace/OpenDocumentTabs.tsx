/** One tab per open document, each closable. */
export function OpenDocumentTabs({
  documents,
  currentDocument,
  dirty,
  onActivate,
  onClose,
}: {
  documents: readonly string[];
  /** The document shown, if a document is. */
  currentDocument: string | null;
  dirty: ReadonlySet<string>;
  onActivate(path: string): void;
  onClose(path: string): void;
}) {
  if (documents.length === 0) return null;

  return (
    <nav aria-label="Open documents" className="changes-tabs workspace-tabs">
      {documents.map((path) => (
        <span key={path} className="changes-tab-group">
          <button
            type="button"
            className="changes-tab"
            aria-current={currentDocument === path ? "page" : undefined}
            title={path}
            onClick={() => { onActivate(path); }}
          >
            {path.slice(path.lastIndexOf("/") + 1)}
            {dirty.has(path) && (
              <span className="changes-tab-dirty">
                <span aria-hidden="true">{" ●"}</span>
                <span className="sr-only"> (unsaved)</span>
              </span>
            )}
          </button>
          <button
            type="button"
            className="changes-tab-close"
            aria-label={`Close ${path}`}
            onClick={() => { onClose(path); }}
          >
            ×
          </button>
        </span>
      ))}
    </nav>
  );
}
