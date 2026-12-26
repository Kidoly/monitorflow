import { CampaignListPage } from "@/components/CampaignList";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("campaigns");

export default function CampaignsPage() {
  return <CampaignListPage />;
}
