import { ApiError, describeError } from "@/lib/api";

import { ErrorState, LoadingBlock, NoPermission } from "./ui/PageState";

/** Whether the API refused `error`'s request to this user (403). */
export function isForbidden(error: unknown): boolean {
  return error instanceof ApiError && error.status === 403;
}

/**
 * What a page or block shows before its first data: why the read failed,
 * with Retry, or that it is loading. `describe` words the error,
 * `describeError` by default; with `forbidden`, a refusal (403) says that
 * the user may not see it instead.
 */
export function LoadState({
  what,
  error,
  onRetry,
  label,
  describe = describeError,
  forbidden,
}: {
  what: string;
  error: unknown;
  onRetry: () => void;
  /** The loading line's words, the usual "Loading" by default. */
  label?: string;
  describe?: (error: unknown) => string;
  /** The title shown when the API refuses the user. */
  forbidden?: string;
}) {
  if (forbidden !== undefined && isForbidden(error)) return <NoPermission title={forbidden} />;
  return error ? <ErrorState what={what} error={describe(error)} onRetry={onRetry} /> : <LoadingBlock label={label} />;
}
