"use client";

import { useRouter } from "next/navigation";
import { useState } from "react";

import { Button } from "@/components/ui/Button";
import { cx } from "@/components/ui/cx";
import { Banner, PageHeader } from "@/components/ui/PageState";
import { SegmentedControl } from "@/components/ui/SegmentedControl";
import { t } from "@/i18n";
import { LOCALES, LOCALE_NAMES, type Locale } from "@/i18n/locale";
import { useLocale } from "@/i18n/LocaleProvider";
import { LOGIN_PATH, api, describeError } from "@/lib/api";
import { roleNames, useMe } from "@/lib/me";
import { setLanguage, setTheme, usePreferences } from "@/lib/preferences";
import { THEMES, type Theme } from "@/lib/theme";

import { SidebarEditor } from "../shell/SidebarEditor";
import { initial } from "../UsersAdmin";
import s from "./Access.module.css";
import { PasswordForm } from "./PasswordForm";

/**
 * `/settings/preferences/`: the signed-in person's own choices (ADR-0137),
 * for everyone, distinct from the server-wide settings around it. The
 * sidebar's user button leads here, so it also holds the password
 * (ADR-0141) and Sign out. Each preference applies at once and is saved
 * with the account.
 */
export function PreferencesPage() {
  const me = useMe();
  const router = useRouter();
  const { preferences, save } = usePreferences();
  const locale = useLocale();
  const [signOutError, setSignOutError] = useState<string | null>(null);
  const [password, setPassword] = useState(false);
  const theme: Theme = preferences.theme ?? "system";
  if (!me) return null;

  async function signOut() {
    setSignOutError(null);
    try {
      await api.logout();
      router.replace(LOGIN_PATH);
    } catch (e) {
      setSignOutError(t("shell.signOutFailed", { error: describeError(e) }));
    }
  }

  const names = roleNames(me);
  const roles = names.charAt(0).toUpperCase() + names.slice(1);

  return (
    <div className={cx(s.page, s.pageWide)}>
      <PageHeader
        title={t("settings.preferences.label")}
        meta={save === "saving" ? t("settings.preferences.saving") : undefined}
      />
      {signOutError && <Banner tone="bad">{signOutError}</Banner>}
      {save === "error" && <Banner tone="bad">{t("settings.preferences.saveFailed")}</Banner>}

      {/* Who is signed in, and what they do with their account. */}
      <section className={s.card} aria-label={t("settings.preferences.accountLabel")}>
        <div className={s.cardHead}>
          <div className={s.stateMain}>
            <span className={cx(s.avatar, s.avatarLarge)} aria-hidden="true">
              {initial(me.username)}
            </span>
            <div>
              <div className={s.who}>{me.username}</div>
              <div className={s.rowSub}>
                {me.provider ? t("settings.preferences.via", { roles, name: me.provider.name }) : roles}
              </div>
            </div>
          </div>
          <div className={s.buttons}>
            {!me.provider && (
              <Button aria-expanded={password} onClick={() => setPassword(!password)}>
                {t("settings.preferences.password.save")}
              </Button>
            )}
            <Button onClick={() => void signOut()}>{t("shell.signOut")}</Button>
          </div>
        </div>
        {/* A provider's account has no password here (ADR-0145). */}
        {me.provider && <p className={s.note}>{t("signIn.keptBy", { name: me.provider.name })}</p>}
        {!me.provider && password && (
          <>
            <h2 id="preferences-password" className={s.cardTitle}>
              {t("settings.preferences.password")}
            </h2>
            <PasswordForm username={me.username} />
          </>
        )}
      </section>

      <section className={s.card} aria-label={t("settings.preferences.appearance")}>
        <div className={s.choice}>
          <span id="preferences-language" className={s.choiceLabel}>
            {t("settings.preferences.language")}
          </span>
          <SegmentedControl
            labelledBy="preferences-language"
            options={LOCALES.map((option) => ({ value: option, label: <span lang={option}>{LOCALE_NAMES[option]}</span> }))}
            value={locale}
            onChange={(option: Locale) => setLanguage(option)}
          />
        </div>
        <div className={s.choice}>
          <span id="preferences-theme" className={s.choiceLabel}>
            {t("settings.preferences.theme")}
          </span>
          <SegmentedControl
            labelledBy="preferences-theme"
            options={THEMES.map((option) => ({ value: option, label: t(`shell.theme.${option}`) }))}
            value={theme}
            onChange={setTheme}
          />
        </div>
      </section>

      <section className={s.card} aria-labelledby="sidebar">
        <h2 id="sidebar" className={s.cardTitle}>
          {t("settings.preferences.sidebar")}
        </h2>
        <SidebarEditor me={me} />
      </section>
    </div>
  );
}
