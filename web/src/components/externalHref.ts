/**
 * `url` when it is an http or https address to link to, else null. A link
 * the server passes on (release notes, a releases page) comes from settings
 * or another service: it never gets a `javascript:` or `data:` link.
 */
export function externalHref(url: string | null | undefined): string | null {
  if (!url) return null;
  try {
    const parsed = new URL(url.trim());
    return parsed.protocol === "http:" || parsed.protocol === "https:" ? parsed.href : null;
  } catch {
    return null;
  }
}
