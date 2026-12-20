import { previewDocument } from "./sandboxedDocument";

export function SandboxedHtml({
  html,
  title,
}: {
  html: string;
  title: string;
}) {
  return (
    <iframe
      title={title}
      sandbox=""
      referrerPolicy="no-referrer"
      srcDoc={previewDocument(html)}
      className="artifact-html-preview"
      data-testid="artifact-html-preview"
    />
  );
}
