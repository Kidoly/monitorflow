import type { Metadata } from "next";
import { Suspense } from "react";

import { WazuhPage } from "@/components/WazuhPage";
import { LoadingBlock } from "@/components/ui/PageState";

export const metadata: Metadata = { title: "Wazuh · MonitorFlow" };

export default function WazuhRoute() {
  return (
    <Suspense fallback={<LoadingBlock />}>
      <WazuhPage />
    </Suspense>
  );
}
