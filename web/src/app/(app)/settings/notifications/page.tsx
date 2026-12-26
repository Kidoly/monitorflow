import { NotificationsPage } from "@/components/NotificationsAdmin";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("notifications");

export default function Notifications() {
  return <NotificationsPage />;
}
