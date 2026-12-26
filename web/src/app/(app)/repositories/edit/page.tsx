import { Suspense } from "react";

import { EditRepositoryPage } from "@/components/repositories/EditRepository";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("repository");

// The repository ID is a query parameter (ADR-0020).
export default function RepositoryPage() {
  return (
    <Suspense fallback={<p role="status">Loading repository…</p>}>
      <EditRepositoryPage />
    </Suspense>
  );
}
