import { Suspense } from "react";

import { AutoUpdatePage } from "@/components/AutoUpdate";
import { LoadingBlock } from "@/components/ui/PageState";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("agentUpdates");

// The open list of agents or relays is a query parameter.
export default function UpdatesPage() {
  return (
    <Suspense fallback={<LoadingBlock />}>
      <AutoUpdatePage />
    </Suspense>
  );
}
