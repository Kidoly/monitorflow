import { Suspense } from "react";

import { NetworkScansPage } from "@/components/NetworkScans";
import { LoadingBlock } from "@/components/ui/PageState";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("scans");

export default function NetworkScansRoute() {
  return (
    <Suspense fallback={<LoadingBlock label="Loading network scans" />}>
      <NetworkScansPage />
    </Suspense>
  );
}
