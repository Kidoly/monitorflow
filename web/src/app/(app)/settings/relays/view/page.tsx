import { Suspense } from "react";

import { RelayView } from "@/components/RelayPage";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("relay");

// The relay ID is a query parameter, as for servers (ADR-0020).
export default function RelayViewPage() {
  return (
    <Suspense fallback={<p role="status">Loading relay…</p>}>
      <RelayView />
    </Suspense>
  );
}
