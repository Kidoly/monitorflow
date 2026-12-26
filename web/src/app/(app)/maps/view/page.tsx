import { Suspense } from "react";

import { NetworkMapView } from "@/components/NetworkMapPage";
import { LoadingBlock } from "@/components/ui/PageState";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("map");

// The map ID is a query parameter, as for servers (ADR-0020).
export default function NetworkMapRoute() {
  return (
    <Suspense fallback={<LoadingBlock label="Loading the network map" />}>
      <NetworkMapView />
    </Suspense>
  );
}
