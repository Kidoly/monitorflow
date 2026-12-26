import { Suspense } from "react";

import { SensorView } from "@/components/SensorPage";
import { LoadingBlock } from "@/components/ui/PageState";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("sensor");

// The server ID and the sensor's metric are query parameters, like the server page's (ADR-0020).
export default function SensorViewPage() {
  return (
    <Suspense fallback={<LoadingBlock label="Loading sensor" />}>
      <SensorView />
    </Suspense>
  );
}
