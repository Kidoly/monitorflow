import Link from "next/link";
import type { ReactNode } from "react";

import own from "./Campaigns.module.css";
import { cx } from "./ui/cx";
import type { Tone } from "./ui/tone";

/*
 * Stand-ins for two pieces of the design foundation (ADR-0202) that are not
 * in `ui/` yet, with the same names and props: `BackLink` (ui/Form) and
 * `Tag` (ui/Pill). Once the foundation is merged, the campaign pages import
 * those instead and this file goes.
 */

/** "← Campaigns": the way back above a campaign's page or its form. */
export function BackLink({ href, children }: { href: string; children: ReactNode }) {
  return (
    <Link href={href} className={own.back}>
      <span aria-hidden="true">← </span>
      {children}
    </Link>
  );
}

/** A small round word next to a name: "2 servers to run again". `large` for a page's title line. */
export function Tag({
  tone = "neutral",
  large = false,
  children,
}: {
  tone?: Tone;
  large?: boolean;
  children: ReactNode;
}) {
  return <span className={cx(own.tag, own[`tag-${tone}`], large && own.tagLarge)}>{children}</span>;
}
