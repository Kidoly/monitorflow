import { ScriptLibrary } from "@/components/ScriptLibrary";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("scripts");

export default function ScriptsPage() {
  return <ScriptLibrary />;
}
