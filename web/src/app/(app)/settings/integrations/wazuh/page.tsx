import { WazuhSettingsPage } from "@/components/WazuhSettings";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("wazuh");

export default function WazuhSettingsRoute() {
  return <WazuhSettingsPage />;
}
