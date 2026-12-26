import { Suspense } from "react";

import { WazuhPage } from "@/components/WazuhPage";
import { LoadingBlock } from "@/components/ui/PageState";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("wazuh");

export default function WazuhRoute() {
  return (
    <Suspense fallback={<LoadingBlock />}>
      <WazuhPage />
    </Suspense>
  );
}
