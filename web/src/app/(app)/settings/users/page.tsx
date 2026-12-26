import { UsersAdminPage } from "@/components/UsersAdmin";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("users");

export default function UsersPage() {
  return <UsersAdminPage />;
}
