import { Suspense } from "react";

import { DesktopPage } from "@/components/DesktopPage";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("remoteDesktop");

/** A server's live remote desktop in a browser tab of its own (ADR-0193), outside the signed-in layout: no navigation. */
export default function DesktopRoute() {
  return (
    <Suspense fallback={null}>
      <DesktopPage />
    </Suspense>
  );
}
