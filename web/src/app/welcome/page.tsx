import { WelcomeForm } from "@/components/WelcomeForm";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("welcome");

export default function WelcomePage() {
  return <WelcomeForm />;
}
