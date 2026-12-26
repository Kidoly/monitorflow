import { SignInSettingsPage } from "@/components/SignInSettings";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("signInSettings");

export default function SignIn() {
  return <SignInSettingsPage />;
}
