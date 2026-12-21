import type { ComponentProps } from "react";

import { t } from "@/i18n";
import type { Tag } from "@/lib/api";

import { fieldClass } from "./ui/Button";

/**
 * A select of "Any server" and the tags `tags` (ADR-0240), its value a
 * tag's ID or "" for none. A tag no longer listed (removed, or out of
 * reach) stays as "A removed tag" so the form does not change it unseen.
 */
export function TagSelect({
  tags,
  value,
  onChange,
  ...props
}: { tags: Tag[]; value: string; onChange: (id: string) => void } & Omit<ComponentProps<"select">, "value" | "onChange">) {
  return (
    <select className={fieldClass} value={value} onChange={(e) => onChange(e.target.value)} {...props}>
      <option value="">{t("tags.select.any")}</option>
      {value && !tags.some((g) => g.id === value) && <option value={value}>{t("tags.select.gone")}</option>}
      {tags.map((g) => (
        <option key={g.id} value={g.id}>
          {g.name}
        </option>
      ))}
    </select>
  );
}
