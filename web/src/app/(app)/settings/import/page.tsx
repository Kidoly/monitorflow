import { ImportPage } from "@/components/imports/ImportPage";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("import");

export default function ImportRoute() {
  return <ImportPage />;
}
