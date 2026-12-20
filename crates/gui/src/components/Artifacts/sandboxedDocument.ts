const CONTENT_POLICY =
  "default-src 'none'; style-src 'unsafe-inline'; img-src data:; font-src data:; form-action 'none'";

export function previewDocument(html: string): string {
  const parsed = new DOMParser().parseFromString(html, "text/html");

  for (const element of parsed.querySelectorAll("meta[http-equiv], base"))
    element.remove();
  for (const element of parsed.querySelectorAll("[target]"))
    element.removeAttribute("target");

  const policy = parsed.createElement("meta");
  policy.httpEquiv = "Content-Security-Policy";
  policy.content = CONTENT_POLICY;

  const base = parsed.createElement("base");
  base.target = "_blank";

  parsed.head.prepend(policy, base);

  return `<!doctype html>\n${parsed.documentElement.outerHTML}`;
}
