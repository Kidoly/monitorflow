import { SettingsPage } from "@/components/SettingsPage";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("general");

export default function Settings() {
  return <SettingsPage />;
}
