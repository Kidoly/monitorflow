import { BackupsPage } from "@/components/BackupsPage";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("backups");

export default function BackupsRoute() {
  return <BackupsPage />;
}
