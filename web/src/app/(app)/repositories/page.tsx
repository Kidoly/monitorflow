import { Suspense } from "react";

import { RepositoryListPage } from "@/components/repositories/RepositoryList";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("repositories");

// The search is a query parameter.
export default function RepositoriesPage() {
  return (
    <Suspense fallback={<p role="status">Loading repositories…</p>}>
      <RepositoryListPage />
    </Suspense>
  );
}
