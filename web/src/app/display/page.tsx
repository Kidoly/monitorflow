import { Suspense } from "react";

import { DisplayScreen } from "@/components/DisplayScreen";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("dashboard");

/** Dashboards on a screen (ADR-0099), outside the signed-in layout: no navigation. */
export default function DisplayPage() {
  return (
    <Suspense fallback={null}>
      <DisplayScreen />
    </Suspense>
  );
}
