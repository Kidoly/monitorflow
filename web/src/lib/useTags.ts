"use client";

import { useEffect, useState } from "react";

import { type Tag, api } from "./api";

/** The tags the user sees (ADR-0240), loaded once; empty until then, and when they cannot be read. */
export function useTags(): Tag[] {
  const [tags, setTags] = useState<Tag[]>([]);
  useEffect(() => {
    const controller = new AbortController();
    api.tags(controller.signal).then(
      (list) => setTags(list.tags),
      () => {},
    );
    return () => controller.abort();
  }, []);
  return tags;
}

/**
 * The tags something covering `customerId` may name: the global ones and
 * the customer's own; for something covering every customer (`null`),
 * the global ones only.
 */
export function tagsFor(tags: Tag[], customerId: string | null): Tag[] {
  return tags.filter((g) => g.customer_id === null || g.customer_id === customerId);
}
