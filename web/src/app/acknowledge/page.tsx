import { AcknowledgeForm } from "@/components/AcknowledgeForm";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("acknowledge");

export default function AcknowledgePage() {
  return <AcknowledgeForm />;
}
