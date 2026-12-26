import { Suspense } from "react";

import { RemediationAuditView } from "@/components/RemediationAudit";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("audit");

// Filters live in the query string, read on the client (ADR-0020).
export default function AuditPage() {
  return (
    <Suspense fallback={<p role="status">Loading the audit log…</p>}>
      <RemediationAuditView />
    </Suspense>
  );
}
