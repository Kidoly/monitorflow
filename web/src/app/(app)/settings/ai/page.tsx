import { AiSettingsPage } from "@/components/AiSettings";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("ai");

export default function Ai() {
  return <AiSettingsPage />;
}
