"use client";

import { usePathname, useRouter } from "next/navigation";
import { useEffect, useState } from "react";

import { t } from "@/i18n";

import styles from "./DemoBanner.module.css";

/** Where the banner's links lead; the website repository sets the first at build time. */
const DEMO_SITE_URL = process.env.NEXT_PUBLIC_MONITORFLOW_SITE_URL || "https://monitorflow.eu";
const DEMO_SOURCE_URL = "https://github.com/Kidoly/monitorflow";

/** Pages of signing in, which the demo skips: its user is always signed in. */
const SIGN_IN = ["/login/", "/setup/", "/welcome/"];

/** Addresses the central server answers itself: files to download, the API and its reference. */
const SERVED = 'a[href^="/api/"], a[href^="/agent/"], a[href^="/trust/"]';

/** How long the banner says a link leads nowhere. */
const NOTICE_MS = 6000;

/**
 * The static demo's banner (docs/demo.md): always on top, saying the data
 * is made up, with links to the website and the source code. It also sends
 * the sign-in pages to the fleet, and says so when a link needs a server
 * instead of letting it open a 404.
 */
export function DemoBanner() {
  const pathname = usePathname();
  const router = useRouter();
  useEffect(() => {
    if (SIGN_IN.includes(pathname) || SIGN_IN.includes(`${pathname}/`)) router.replace("/");
  }, [pathname, router]);

  const [clicks, setClicks] = useState(0);
  useEffect(() => {
    const onClick = (event: MouseEvent) => {
      if (!(event.target instanceof Element && event.target.closest(SERVED))) return;
      event.preventDefault();
      setClicks((n) => n + 1);
    };
    document.addEventListener("click", onClick, true);
    return () => document.removeEventListener("click", onClick, true);
  }, []);
  useEffect(() => {
    if (clicks === 0) return;
    const timer = setTimeout(() => setClicks(0), NOTICE_MS);
    return () => clearTimeout(timer);
  }, [clicks]);

  return (
    <div className={styles.banner} role="note">
      <span className={styles.text} role="status">
        {t(clicks > 0 ? "common.demo.noServer" : "common.demo.banner")}
      </span>
      <a href={DEMO_SITE_URL}>{t("common.demo.website")}</a>
      <a href={DEMO_SOURCE_URL} rel="noopener">
        {t("common.demo.source")}
      </a>
    </div>
  );
}
