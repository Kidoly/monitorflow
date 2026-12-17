import type { Metadata } from "next";
import { Suspense } from "react";

import { NewNetworkScanPage } from "@/components/NetworkScanForm";
import { LoadingBlock } from "@/components/ui/PageState";

export const metadata: Metadata = { title: "New network scan · MonitorFlow" };

export default function NewNetworkScanRoute() {
  return (
    <Suspense fallback={<LoadingBlock label="Loading the form" />}>
      <NewNetworkScanPage />
    </Suspense>
  );
}
