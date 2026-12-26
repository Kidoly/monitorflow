import { IntegrationsPage } from "@/components/IntegrationsAdmin";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("webhooks");

export default function Webhooks() {
  return <IntegrationsPage />;
}
