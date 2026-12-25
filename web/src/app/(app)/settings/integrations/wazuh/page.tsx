import type { Metadata } from "next";

import { WazuhSettingsPage } from "@/components/WazuhSettings";

export const metadata: Metadata = { title: "Wazuh · MonitorFlow" };

export default function WazuhSettingsRoute() {
  return <WazuhSettingsPage />;
}
