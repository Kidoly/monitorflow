import { TokensAdminPage } from "@/components/TokensAdmin";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("addServers");

export default function TokensPage() {
  return <TokensAdminPage />;
}
