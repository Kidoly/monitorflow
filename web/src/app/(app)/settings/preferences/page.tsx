import { PreferencesPage } from "@/components/settings/PreferencesPage";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("preferences");

export default function PreferencesRoute() {
  return <PreferencesPage />;
}
