import { OnCallPage } from "@/components/OnCall";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("onCall");

export default function Page() {
  return <OnCallPage />;
}
