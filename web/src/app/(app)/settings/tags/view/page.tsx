import { Suspense } from "react";

import { TagView } from "@/components/TagPage";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("tag");

// The tag ID is a query parameter, as for servers (ADR-0020).
export default function TagViewPage() {
  return (
    <Suspense fallback={<p role="status">Loading tag…</p>}>
      <TagView />
    </Suspense>
  );
}
