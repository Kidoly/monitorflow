import { SetupForm } from "@/components/SetupForm";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("setup");

export default function SetupPage() {
  return <SetupForm />;
}
