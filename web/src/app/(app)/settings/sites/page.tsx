import { SitesAdminPage } from "@/components/SitesAdmin";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("sites");

export default function SitesPage() {
  return <SitesAdminPage />;
}
