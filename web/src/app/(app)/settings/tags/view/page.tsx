import type { Metadata } from "next";
import { Suspense } from "react";

import { TagView } from "@/components/TagPage";

export const metadata: Metadata = { title: "Tag · MonitorFlow" };

// The tag ID is a query parameter, as for servers (ADR-0020).
export default function TagViewPage() {
  return (
    <Suspense fallback={<p role="status">Loading tag…</p>}>
      <TagView />
    </Suspense>
  );
}
