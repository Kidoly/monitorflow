import type { stubFetch } from "@/test/fetch";

/** JSON as parsed: as loosely typed as `JSON.parse` gives it. */
type Parsed = ReturnType<typeof JSON.parse>;

/**
 * For tests: the JSON bodies a stubbed `fetch` was sent for `key`
 * ("METHOD /path?query"), oldest first.
 */
export function sentBodies(fetchMock: ReturnType<typeof stubFetch>, key: string): Parsed[] {
  return fetchMock.mock.calls
    .filter(([input, init]) => `${init?.method ?? "GET"} ${String(input)}` === key)
    .map(([, init]) => JSON.parse(String(init?.body)));
}

/** For tests: the JSON body of the first request a stubbed `fetch` got for `key`. */
export function sentBody(fetchMock: ReturnType<typeof stubFetch>, key: string): Parsed {
  return sentBodies(fetchMock, key)[0];
}
