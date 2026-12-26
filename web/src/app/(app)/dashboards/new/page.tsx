import { Suspense } from "react";

import { DashboardNew } from "@/components/Dashboards";
import { LoadingBlock } from "@/components/ui/PageState";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("newDashboard");

// A new dashboard has its own address (ADR-0215); `/dashboards/view/?new=1` comes here.
export default function Page() {
  return (
    <Suspense fallback={<LoadingBlock label="Loading dashboard" />}>
      <DashboardNew />
    </Suspense>
  );
}
