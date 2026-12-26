import { AuthGuard } from "@/components/AuthGuard";
import { PageNotFound } from "@/components/PageNotFound";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("notFound");

// Exported as /404.html, which the web server answers with for any address
// without a file. It keeps the menu, so a wrong address is no dead end.
export default function NotFoundPage() {
  return (
    <AuthGuard>
      <PageNotFound />
    </AuthGuard>
  );
}
