import { Suspense } from "react";

import { DashboardsPage } from "@/components/Dashboards";
import { LoadingBlock } from "@/components/ui/PageState";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("dashboards");

export default function Page() {
  return (
    <Suspense fallback={<LoadingBlock label="Loading dashboards" />}>
      <DashboardsPage />
    </Suspense>
  );
}
