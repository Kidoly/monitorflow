import { Suspense } from "react";

import { ScriptRunView } from "@/components/ScriptRunPage";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("scriptRun");

// The run ID is a query parameter, as for servers (ADR-0020).
export default function ScriptRunViewPage() {
  return (
    <Suspense fallback={<p role="status">Loading run…</p>}>
      <ScriptRunView />
    </Suspense>
  );
}
