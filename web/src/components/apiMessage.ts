import { ApiError, describeError } from "@/lib/api";

/** `message` as a sentence: a capital first, a full stop last. */
export function sentence(message: string): string {
  return `${message.charAt(0).toUpperCase()}${message.slice(1)}.`;
}

/**
 * The API's own words when it answered with one of `statuses` (a refused
 * form says what is wrong with it), else the usual sentence for `error`.
 */
export function apiMessage(error: unknown, ...statuses: number[]): string {
  return error instanceof ApiError && statuses.includes(error.status) ? error.message : describeError(error);
}
