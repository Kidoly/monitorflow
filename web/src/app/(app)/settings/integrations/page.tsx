import { IntegrationsCatalogue } from "@/components/IntegrationsCatalogue";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("integrations");

export default function Integrations() {
  return <IntegrationsCatalogue />;
}
