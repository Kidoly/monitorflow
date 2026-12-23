import { File as NodeFile } from "node:buffer";
import { gunzipSync } from "node:zlib";

import { describe, expect, it } from "vitest";

import { fileBody } from "./importFile";

// jsdom's File has no stream().
const File = NodeFile as unknown as typeof globalThis.File;

describe("fileBody", () => {
  it("sends a small file as its text", async () => {
    expect(await fileBody(new File(["é: 1"], "a.yaml"))).toEqual({ name: "a.yaml", content: "é: 1" });
  });

  it("sends what is not UTF-8 in base64", async () => {
    const bytes = new Uint8Array([0xe9, 0x41]);
    expect(await fileBody(new File([bytes], "a.dat"))).toEqual({ name: "a.dat", content: "6UE=", base64: true });
  });

  it("compresses a large file", async () => {
    const text = Array.from({ length: 200_000 }, (_, i) => `line ${i * 7919}`).join("\n");
    const body = await fileBody(new File([text], "PRTG Configuration.dat"));
    expect(body).toMatchObject({ name: "PRTG Configuration.dat", base64: true, gzip: true });
    expect(body.content.length).toBeLessThan(text.length);
    expect(gunzipSync(Buffer.from(body.content, "base64")).toString()).toBe(text);
  });
});
