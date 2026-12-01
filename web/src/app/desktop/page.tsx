import type { Metadata } from "next";
import { Suspense } from "react";

import { DesktopPage } from "@/components/DesktopPage";

export const metadata: Metadata = { title: "Remote desktop · MonitorFlow" };

/** A server's live remote desktop in a browser tab of its own (ADR-0193), outside the signed-in layout: no navigation. */
export default function DesktopRoute() {
  return (
    <Suspense fallback={null}>
      <DesktopPage />
    </Suspense>
  );
}
