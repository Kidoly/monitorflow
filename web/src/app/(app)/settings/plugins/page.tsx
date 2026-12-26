import { PluginsPage } from "@/components/PluginsPage";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("plugins");

export default function PluginsRoute() {
  return <PluginsPage />;
}
