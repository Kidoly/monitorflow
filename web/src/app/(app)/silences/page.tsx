import { SilencesPage } from "@/components/Silences";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("silences");

export default function Page() {
  return <SilencesPage />;
}
