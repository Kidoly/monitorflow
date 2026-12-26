import { AddDevicePage } from "@/components/AddDevice";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("addDevice");

export default function AddDeviceRoute() {
  return <AddDevicePage />;
}
