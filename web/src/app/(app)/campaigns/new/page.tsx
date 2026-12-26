import { Suspense } from "react";

import { NewCampaignPage } from "@/components/CampaignForm";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("newCampaign");

// `?edit=` and `?from=` name a campaign as a query parameter (ADR-0020).
export default function NewCampaign() {
  return (
    <Suspense fallback={<p role="status">Loading…</p>}>
      <NewCampaignPage />
    </Suspense>
  );
}
