import type { ReactNode } from "react";

import { type Me, type Site, api } from "@/lib/api";
import { administersEverything, multiCustomer } from "@/lib/me";
import { scopeName } from "@/lib/notifications";

import styles from "./AdminPages.module.css";
import type { Column } from "./ui/DataTable";
import { CopyButton } from "./ui/SecretField";

/** The customers and sites the user sees, for scope choices and names. */
export async function loadPlaces(signal: AbortSignal) {
  const [{ customers }, { sites }] = await Promise.all([api.customers(signal), api.sites(signal)]);
  return { customers, sites };
}

/** `input` with its label above and an optional note below; `key` when it is one of a list. */
export function field(label: string, input: ReactNode, note?: ReactNode, key?: string) {
  return (
    <label key={key} className={styles.field}>
      {label}
      {input}
      {note && <span className={styles.fieldNote}>{note}</span>}
    </label>
  );
}

/** The host of `url`, or `url` itself when it is not one. */
export function urlHost(url: string | undefined): string {
  try {
    return new URL(url ?? "").host;
  } catch {
    return url ?? "";
  }
}

type Covered = Parameters<typeof scopeName>[0];

/**
 * Whether a list of channels or integrations names what each covers: not
 * for a global administrator of one site whose rows all cover everything.
 */
export function showsScope(me: Me | null, sites: Site[], rows: Covered[]): boolean {
  return !administersEverything(me) || multiCustomer(me) || sites.length > 1 || rows.some((row) => row.customer_id);
}

/** The "About" column: what a row covers, dimmed when it is everything or a whole customer named once. */
export function scopeColumn<T extends Covered>(header: string, severalCustomers: boolean): Column<T> {
  return {
    key: "scope",
    header,
    cell: (row) =>
      row.customer_id ? scopeName(row, severalCustomers) : <span className={styles.dim}>{scopeName(row, false)}</span>,
  };
}

/**
 * A command or configuration to paste, with Copy: named by `label`, or by
 * the element `labelledBy` points at.
 */
export function CopySnippet({
  text,
  copyName,
  label,
  labelledBy,
}: {
  text: string;
  copyName: string;
  label?: string;
  labelledBy?: string;
}) {
  return (
    <div className={styles.snippet}>
      <pre className={styles.code} aria-label={label} aria-labelledby={labelledBy}>
        {text}
      </pre>
      <CopyButton text={text} name={copyName} size="small" className={styles.snippetCopy} />
    </div>
  );
}
