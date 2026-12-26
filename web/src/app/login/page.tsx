import { LoginForm } from "@/components/LoginForm";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("signIn");

export default function LoginPage() {
  return <LoginForm />;
}
