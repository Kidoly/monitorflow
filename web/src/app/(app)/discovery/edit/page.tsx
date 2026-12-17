import type { Metadata } from "next";
import { Suspense } from "react";

import { EditNetworkScanPage } from "@/components/NetworkScanForm";
import { LoadingBlock } from "@/components/ui/PageState";

export const metadata: Metadata = { title: "Change a network scan · MonitorFlow" };

// The scan ID is a query parameter, as for servers (ADR-0020).
export default function EditNetworkScanRoute() {
  return (
    <Suspense fallback={<LoadingBlock label="Loading the network scan" />}>
      <EditNetworkScanPage />
    </Suspense>
  );
}
