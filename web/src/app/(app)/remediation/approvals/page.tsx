import { Suspense } from "react";

import { ApprovalQueue } from "@/components/ApprovalQueue";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("approvals");

// The tier filter and the scope live in the query string, read on the client.
export default function ApprovalsPage() {
  return (
    <Suspense fallback={<p role="status">Loading approvals…</p>}>
      <ApprovalQueue />
    </Suspense>
  );
}
