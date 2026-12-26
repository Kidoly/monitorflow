import { RelayListPage } from "@/components/RelayList";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("relays");

export default function RelaysPage() {
  return <RelayListPage />;
}
