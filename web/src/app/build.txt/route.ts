import { BUILD } from "@/lib/build";

// Exported as the plain file `build.txt`, which `servedBuild` reads.
export const dynamic = "force-static";

export function GET(): Response {
  return new Response(BUILD, { headers: { "Content-Type": "text/plain" } });
}
