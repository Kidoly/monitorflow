import { SettingsIndex } from "@/components/settings/SettingsIndex";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("settings");

export default function Settings() {
  return <SettingsIndex />;
}
