/** Elements whose text comes from elsewhere, shown as it is: a log, a command's output, code. */
const VERBATIM = "code, pre, script, style, textarea, [data-verbatim]";

const ISO = /\b20\d\d-\d\d-\d\d(?=$|[T\s,;:)]|\.(?:\s|$))/;

/**
 * The texts under `root` that show a date as "2026-12-24", including what
 * only a screen reader or a tooltip says. `vitest.setup.ts` expects none
 * after every test: people read "24 Dec 2026" (`components/ui/time.ts`).
 */
export function shownIsoDates(root: HTMLElement): string[] {
  const shown: string[] = [];
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
  while (walker.nextNode()) {
    const node = walker.currentNode;
    if (ISO.test(node.nodeValue ?? "") && !node.parentElement?.closest(VERBATIM)) shown.push(node.nodeValue!);
  }
  for (const element of root.querySelectorAll("[title], [aria-label]")) {
    if (element.closest(VERBATIM)) continue;
    for (const name of ["title", "aria-label"]) {
      const value = element.getAttribute(name) ?? "";
      if (ISO.test(value)) shown.push(value);
    }
  }
  return shown;
}
