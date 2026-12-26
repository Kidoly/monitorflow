import { Suspense } from "react";

import { MirrorView } from "@/components/MirrorPage";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("mirror");

// The mirror ID is a query parameter, as for servers (ADR-0020).
export default function MirrorViewPage() {
  return (
    <Suspense fallback={<p role="status">Loading mirror…</p>}>
      <MirrorView />
    </Suspense>
  );
}
