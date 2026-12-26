import { SoftwareCatalog } from "@/components/SoftwareCatalog";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("software");

export default function SoftwareCatalogPage() {
  return <SoftwareCatalog />;
}
