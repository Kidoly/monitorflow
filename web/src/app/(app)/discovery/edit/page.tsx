import { Suspense } from "react";

import { EditNetworkScanPage } from "@/components/NetworkScanForm";
import { LoadingBlock } from "@/components/ui/PageState";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("editScan");

// The scan ID is a query parameter, as for servers (ADR-0020).
export default function EditNetworkScanRoute() {
  return (
    <Suspense fallback={<LoadingBlock label="Loading the network scan" />}>
      <EditNetworkScanPage />
    </Suspense>
  );
}
