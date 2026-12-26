import { Suspense } from "react";

import { NetworkMapsPage } from "@/components/NetworkMaps";
import { LoadingBlock } from "@/components/ui/PageState";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("maps");

export default function NetworkMapsRoute() {
  return (
    <Suspense fallback={<LoadingBlock label="Loading network maps" />}>
      <NetworkMapsPage />
    </Suspense>
  );
}
