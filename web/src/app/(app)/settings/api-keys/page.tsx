import { ApiKeysPage } from "@/components/ApiKeys";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("apiKeys");

export default function ApiKeysRoute() {
  return <ApiKeysPage />;
}
