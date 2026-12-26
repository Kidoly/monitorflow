import { LicensePage } from "@/components/LicensePage";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("license");

export default function LicenseRoute() {
  return <LicensePage />;
}
