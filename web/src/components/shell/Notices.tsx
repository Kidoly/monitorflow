"use client";

// What global administrators are told on every page, above it, each
// notice leaving out the page it leads to: that page has the rest. The
// Settings page leaves them all out: its own banner and tiles say it.

import Link from "next/link";
import { usePathname } from "next/navigation";
import type { ReactNode } from "react";

import { Banner } from "@/components/ui/PageState";
import type { Tone } from "@/components/ui/tone";
import { t } from "@/i18n";
import { api } from "@/lib/api";
import { authorityNotice } from "@/lib/certificateAuthority";
import { licenseNotice } from "@/lib/license";
import { CERTIFICATE_AUTHORITY_PATH, LICENSE_PATH, SERVER_UPDATE_PATH, SETTINGS_PATH } from "@/lib/routes";
import { inProgress } from "@/lib/serverUpdate";
import { usePolledData } from "@/lib/usePolledData";

import styles from "./Shell.module.css";

const HOUR_MS = 60 * 60 * 1000;

/** What `fetcher` says every `intervalMs`, except on `page` and on Settings, where the notice would repeat it. */
function useNotice<T>(fetcher: (signal: AbortSignal) => Promise<T>, intervalMs: number, page: string): T | null {
  const pathname = usePathname();
  const view = usePolledData(fetcher, { intervalMs }).data;
  const repeated = pathname.startsWith(page.slice(0, -1)) || pathname === SETTINGS_PATH || pathname === SETTINGS_PATH.slice(0, -1);
  return view && !repeated ? view : null;
}

function Notice({ tone, children }: { tone: Tone; children: ReactNode }) {
  return (
    <div className={styles.notice}>
      <Banner tone={tone}>{children}</Banner>
    </div>
  );
}

/**
 * A newer release exists (ADR-0061). Nothing shows when there is none, or
 * when the server cannot tell. Releases come rarely: the daily check is
 * what moves this.
 */
export function UpdateBanner() {
  const view = useNotice(api.serverUpdate, HOUR_MS, SERVER_UPDATE_PATH);
  if (!view?.available || inProgress(view.update, view.requested)) return null;
  return (
    <Notice tone="info">
      <strong>{t("shell.update.available", { version: view.available.version })}</strong>{" "}
      {t("shell.update.running", { version: view.running_version })}{" "}
      <Link href={SERVER_UPDATE_PATH}>{t("shell.update.review")}</Link>
    </Notice>
  );
}

/**
 * The certificate authority needs them (ADR-0088): an emergency change
 * under way, a restore that brought back a retired one, machines that need
 * a new install, or an authority close to its end. An emergency or a
 * restore is worth knowing within minutes; expiry takes months.
 */
export function CertificateAuthorityBanner() {
  const view = useNotice(api.certificateAuthority, 10 * 60 * 1000, CERTIFICATE_AUTHORITY_PATH);
  const notice = view && authorityNotice(view);
  if (!view || !notice) return null;
  const urgent = view.rotation?.emergency || view.restored_retired_at || view.cut_off.length > 0;
  return (
    <Notice tone={urgent ? "bad" : "warn"}>
      <strong>{notice}</strong> <Link href={CERTIFICATE_AUTHORITY_PATH}>{t("shell.authority.see")}</Link>
    </Notice>
  );
}

/**
 * The Enterprise license no longer covers adding central servers, once one
 * was added (ADR-0100). A single central server never sees it. Expiry
 * counts in days.
 */
export function LicenseBanner() {
  const view = useNotice(api.license, HOUR_MS, LICENSE_PATH);
  const notice = view && licenseNotice(view);
  if (!view || !notice) return null;
  return (
    <Notice tone={view.state === "expires_soon" ? "warn" : "bad"}>
      <strong>{notice}</strong> <Link href={LICENSE_PATH}>{t("shell.license.see")}</Link>
    </Notice>
  );
}
