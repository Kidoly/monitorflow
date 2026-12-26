import { ApiDocsPage } from "@/components/ApiDocs";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("apiDocs");

export default function ApiDocsRoute() {
  return <ApiDocsPage />;
}
