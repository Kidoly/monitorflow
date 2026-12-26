import { Suspense } from "react";

import { NewNetworkScanPage } from "@/components/NetworkScanForm";
import { LoadingBlock } from "@/components/ui/PageState";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("newScan");

export default function NewNetworkScanRoute() {
  return (
    <Suspense fallback={<LoadingBlock label="Loading the form" />}>
      <NewNetworkScanPage />
    </Suspense>
  );
}
