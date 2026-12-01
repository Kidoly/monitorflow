import { describeError } from "@/lib/api";

import { ErrorState, LoadingBlock } from "./ui/PageState";

/**
 * What a page or block shows before its first data: why the read failed,
 * with Retry, or that it is loading. `describe` words the error,
 * `describeError` by default.
 */
export function LoadState({
  what,
  error,
  onRetry,
  label,
  describe = describeError,
}: {
  what: string;
  error: unknown;
  onRetry: () => void;
  /** The loading line's words, the usual "Loading" by default. */
  label?: string;
  describe?: (error: unknown) => string;
}) {
  return error ? <ErrorState what={what} error={describe(error)} onRetry={onRetry} /> : <LoadingBlock label={label} />;
}
