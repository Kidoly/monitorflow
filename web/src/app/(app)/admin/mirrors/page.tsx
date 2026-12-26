import { Suspense } from "react";

import { MirrorListPage } from "@/components/MirrorList";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("mirrors");

// Filters and sort are query parameters.
export default function MirrorsPage() {
  return (
    <Suspense fallback={<p role="status">Loading mirrors…</p>}>
      <MirrorListPage />
    </Suspense>
  );
}
