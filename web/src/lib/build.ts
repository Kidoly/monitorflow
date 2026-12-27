import { asset } from "./basePath";

/** The build this page's code comes from; empty in tests. */
export const BUILD = process.env.NEXT_PUBLIC_MONITORFLOW_BUILD ?? "";

/**
 * The build the web server has now, read past every cache; null when it
 * cannot tell, such as while it restarts for an update.
 */
export async function servedBuild(signal?: AbortSignal): Promise<string | null> {
  const response = await fetch(asset("/build.txt"), { cache: "no-store", signal });
  const type = response.headers.get("Content-Type") ?? "";
  if (!response.ok || !type.startsWith("text/plain")) return null;
  return (await response.text()).trim() || null;
}
