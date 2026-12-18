import type { Metadata } from "next";
import { Suspense } from "react";

import { DashboardNew } from "@/components/Dashboards";
import { LoadingBlock } from "@/components/ui/PageState";

export const metadata: Metadata = { title: "New dashboard · MonitorFlow" };

// A new dashboard has its own address (ADR-0215); `/dashboards/view/?new=1` comes here.
export default function Page() {
  return (
    <Suspense fallback={<LoadingBlock label="Loading dashboard" />}>
      <DashboardNew />
    </Suspense>
  );
}
