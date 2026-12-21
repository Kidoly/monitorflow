import type { Metadata } from "next";

import { TagsPage } from "@/components/Tags";

export const metadata: Metadata = { title: "Tags · MonitorFlow" };

export default function SettingsTagsPage() {
  return <TagsPage />;
}
