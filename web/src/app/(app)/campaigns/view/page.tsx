import { Suspense } from "react";

import { CampaignView } from "@/components/CampaignPage";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("campaign");

// The campaign ID is a query parameter, as for servers (ADR-0020).
export default function CampaignViewPage() {
  return (
    <Suspense fallback={<p role="status">Loading campaign…</p>}>
      <CampaignView />
    </Suspense>
  );
}
