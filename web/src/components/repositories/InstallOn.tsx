"use client";

import { type FormEvent, useEffect, useId, useRef, useState } from "react";

import { Button } from "@/components/ui/Button";
import { Combobox } from "@/components/ui/Combobox";
import { FormActions, FormCard, FormCell } from "@/components/ui/Form";
import { Banner } from "@/components/ui/PageState";
import { t } from "@/i18n";
import { type Me, type Repository, api, describeError } from "@/lib/api";
import { multiCustomer } from "@/lib/me";
import { placesFor } from "@/lib/repositories";
import { serverHref, siteHref } from "@/lib/routes";
import { usePolledData } from "@/lib/usePolledData";

import styles from "./Repositories.module.css";

/** Where a repository was just sent. */
export interface Sent {
  repository: string;
  place: string;
  href: string;
}

/**
 * Gives `repository` to a site or a server (ADR-0238), above the list: a
 * table that scrolls would cut its choices. It takes the focus, as the menu
 * that opens it may be far down. The
 * server's Updates tab and the site's page then show where it stands.
 */
export function InstallOn({
  me,
  repository,
  onDone,
  onCancel,
}: {
  me: Me;
  repository: Repository;
  onDone: (sent: Sent) => void;
  onCancel: () => void;
}) {
  const sites = usePolledData(api.sites);
  const servers = usePolledData(api.servers);
  const [chosen, setChosen] = useState("");
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const form = useRef<HTMLFormElement>(null);
  const field = useId();
  useEffect(() => form.current?.focus(), []);

  const ready = sites.data !== undefined && servers.data !== undefined;
  const places = placesFor(me, repository, sites.data?.sites ?? [], servers.data?.servers ?? []);
  const none = ready && places.sites.length + places.servers.length === 0;
  const customers = multiCustomer(me);
  const failed = sites.error ?? servers.error;
  const shownError = error ?? (!ready && failed ? describeError(failed) : null);
  const title = t("repositories.install.title", { name: repository.name });

  const send = async (event: FormEvent) => {
    event.preventDefault();
    const site = places.sites.find((s) => s.id === chosen);
    const server = places.servers.find((s) => s.id === chosen);
    if (!site && !server) return;
    setSaving(true);
    setError(null);
    try {
      if (site) await api.addSiteRepository(site.id, repository.id);
      else await api.addServerRepository(server!.id, repository.id);
      onDone({
        repository: repository.name,
        place: site?.name ?? server!.hostname,
        href: site ? siteHref(site.id) : serverHref(server!.id, "updates"),
      });
    } catch (e) {
      setError(t("repositories.install.failed", { error: describeError(e) }));
      setSaving(false);
    }
  };

  return (
    <FormCard ref={form} title={title} description={none ? undefined : t("repositories.install.note")} onSubmit={send} tabIndex={-1}>
      {none ? (
        <p className={styles.keyLine}>{t(`repositories.install.none.${repository.family}`)}</p>
      ) : (
        <FormCell>
          <label id={`${field}-label`} className={styles.place} htmlFor={field}>
            {t("repositories.install.place")}
          </label>
          <Combobox
            id={field}
            labelledBy={`${field}-label`}
            placeholder={t("repositories.install.placeholder")}
            groups={[
              {
                key: "sites",
                label: t("repositories.install.sites"),
                options: places.sites.map((s) => ({ value: s.id, label: s.name, detail: customers ? s.customer_name : undefined })),
              },
              {
                key: "servers",
                label: t("repositories.install.servers"),
                options: places.servers.map((s) => ({ value: s.id, label: s.hostname, detail: s.site_name })),
              },
            ]}
            value={chosen}
            onChange={setChosen}
            note={ready || failed ? undefined : t("repositories.install.loading")}
          />
        </FormCell>
      )}
      {shownError && <Banner tone="bad">{shownError}</Banner>}
      <FormActions>
        {!none && (
          <Button variant="k" type="submit" disabled={saving || chosen === ""}>
            {t(saving ? "repositories.install.sending" : "repositories.install.submit")}
          </Button>
        )}
        <Button onClick={onCancel} disabled={saving}>
          {t("repositories.form.cancel")}
        </Button>
      </FormActions>
    </FormCard>
  );
}
