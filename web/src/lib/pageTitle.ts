import type { Metadata } from "next";

import { t } from "@/i18n";
import { en, fr } from "@/i18n/messages";

export type PageName = keyof typeof en.pages;

const SUFFIX = " · MonitorFlow";

/**
 * The `metadata` of a page: its tab title from the `pages` messages. The
 * static HTML has it in English; `DocumentTitle` puts it in the person's
 * language once the page runs.
 */
export function pageMetadata(name: PageName): Metadata {
  return { title: `${en.pages[name]}${SUFFIX}` };
}

/** The page each title names, in any language. */
const NAMES = new Map<string, PageName>(
  [fr.pages, en.pages].flatMap((titles) =>
    Object.entries(titles).map(([name, title]) => [`${String(title)}${SUFFIX}`, name as PageName] as const),
  ),
);

/** `title` in the active language when it is a page's; else as it is: "web-1 · MonitorFlow". */
export function translatedTitle(title: string): string {
  const name = NAMES.get(title);
  return name ? `${t(`pages.${name}`)}${SUFFIX}` : title;
}
