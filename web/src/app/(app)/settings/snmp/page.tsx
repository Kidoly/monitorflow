import { SnmpLibraryPage } from "@/components/SnmpLibrary";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("snmp");

export default function SnmpLibrary() {
  return <SnmpLibraryPage />;
}
