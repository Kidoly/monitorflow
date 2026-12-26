import { Suspense } from "react";

import { ScriptView } from "@/components/ScriptPage";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("script");

// The script ID is a query parameter, as for servers (ADR-0020).
export default function ScriptViewPage() {
  return (
    <Suspense fallback={<p role="status">Loading script…</p>}>
      <ScriptView />
    </Suspense>
  );
}
