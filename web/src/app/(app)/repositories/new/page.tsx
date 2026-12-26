import { Suspense } from "react";

import { AddRepositoryPage } from "@/components/repositories/AddRepository";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("newRepository");

// The software chosen is a query parameter.
export default function NewRepositoryPage() {
  return (
    <Suspense fallback={<p role="status">Loading repositories…</p>}>
      <AddRepositoryPage />
    </Suspense>
  );
}
