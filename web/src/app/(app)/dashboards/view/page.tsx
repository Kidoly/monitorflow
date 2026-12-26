import { Suspense } from "react";

import { DashboardView } from "@/components/Dashboards";
import { LoadingBlock } from "@/components/ui/PageState";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("dashboard");

// The dashboard ID is a query parameter, as for servers (ADR-0020).
export default function Page() {
  return (
    <Suspense fallback={<LoadingBlock label="Loading dashboard" />}>
      <DashboardView />
    </Suspense>
  );
}
