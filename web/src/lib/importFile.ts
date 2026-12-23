import type { ImportFile } from "./api";

/** From this size on a file is compressed: below, the request is small as it is. */
const COMPRESS_FROM = 1024 * 1024;

/** `bytes` in base64, in parts: one call takes only so many arguments. */
function base64(bytes: Uint8Array): string {
  // A multiple of 3, so that only the last part is padded.
  const part = 3 * 8192;
  const out: string[] = [];
  for (let i = 0; i < bytes.length; i += part)
    out.push(btoa(String.fromCharCode(...bytes.subarray(i, i + part))));
  return out.join("");
}

/**
 * A file as an import sends it: its text, base64 when it is not UTF-8, and
 * compressed when it is large, as PRTG's configuration is.
 */
export async function fileBody(file: File): Promise<ImportFile> {
  if (file.size >= COMPRESS_FROM && typeof CompressionStream !== "undefined") {
    const stream = file.stream().pipeThrough(new CompressionStream("gzip"));
    const bytes = new Uint8Array(await new Response(stream).arrayBuffer());
    return { name: file.name, content: base64(bytes), base64: true, gzip: true };
  }
  const bytes = new Uint8Array(await file.arrayBuffer());
  try {
    return {
      name: file.name,
      content: new TextDecoder("utf-8", { fatal: true }).decode(bytes),
    };
  } catch {
    return { name: file.name, content: base64(bytes), base64: true };
  }
}
