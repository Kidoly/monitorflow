import { AutomationRules } from "@/components/AutomationRules";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("automation");

export default function AutomationPage() {
  return <AutomationRules />;
}
