import type { RefObject } from "react";

/**
 * The secrets taken from the address, by page path, for this page load only.
 * A page can mount again after its fragment is gone: LocaleProvider draws it
 * in English, then once more under a new key in the person's language. Kept
 * in a ref alone, the secret was lost there, and a one-time link opened in a
 * French browser said it had none.
 */
const taken = new Map<string, string>();

/**
 * The secret of a one-time link (`/setup/#<token>`, `/welcome/#<token>`,
 * an acknowledge link), read once into `held`: the fragment is then
 * removed, keeping the secret out of the history and of anything copied
 * from the address bar. A later mount of the same page, or a second run of
 * the effect in development, gets the same secret. Empty when the link has
 * none.
 */
export function takeFragmentSecret(held: RefObject<string | null>): string {
  if (held.current === null) {
    const path = window.location.pathname;
    const fragment = window.location.hash.slice(1);
    if (fragment) {
      taken.set(path, fragment);
      window.history.replaceState(null, "", path);
    }
    held.current = fragment || (taken.get(path) ?? "");
  }
  return held.current;
}

/** Forgets the secrets taken so far; for tests. */
export function forgetFragmentSecrets(): void {
  taken.clear();
}
