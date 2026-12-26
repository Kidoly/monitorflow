import { CertificateAuthorityPage } from "@/components/CertificateAuthorityPage";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("certificateAuthority");

export default function CertificateAuthorityRoute() {
  return <CertificateAuthorityPage />;
}
