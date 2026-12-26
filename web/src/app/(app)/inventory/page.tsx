import { Suspense } from "react";

import { InventorySearchPage } from "@/components/InventorySearch";
import { LoadingBlock } from "@/components/ui/PageState";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("inventory");

export default function InventoryRoute() {
  return (
    <Suspense fallback={<LoadingBlock label="Loading the inventory" />}>
      <InventorySearchPage />
    </Suspense>
  );
}
