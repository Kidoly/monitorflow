import { TagsPage } from "@/components/Tags";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("tags");

export default function SettingsTagsPage() {
  return <TagsPage />;
}
