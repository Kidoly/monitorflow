import { Suspense } from "react";

import { IncidentView } from "@/components/IncidentPage";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("incident");

// The incident ID is a query parameter, like the server page's (ADR-0020).
export default function IncidentViewPage() {
  return (
    <Suspense fallback={<p role="status">Loading incident…</p>}>
      <IncidentView />
    </Suspense>
  );
}
