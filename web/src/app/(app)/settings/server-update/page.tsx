import { ServerUpdatePage } from "@/components/ServerUpdatePage";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("serverUpdate");

export default function ServerUpdateRoute() {
  return <ServerUpdatePage />;
}
