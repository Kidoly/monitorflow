"use client";

import Link from "next/link";
import { type FormEvent, useEffect, useId, useState } from "react";

import { Card } from "@/components/fleetSettings/ui/Card";
import { Field, FieldGroup, FormActions, FormCard } from "@/components/fleetSettings/ui/Form";
import { Dot } from "@/components/fleetSettings/ui/Pill";
import fleet from "@/components/fleetSettings/Fleet.module.css";
import { Button, fieldClass } from "@/components/ui/Button";
import { cx } from "@/components/ui/cx";
import { SegmentedControl } from "@/components/ui/SegmentedControl";
import { rich, t } from "@/i18n";
import { type CreatedInstallKey, type Me, type Relay, type Site, api, describeError } from "@/lib/api";
import { placeLabel } from "@/lib/customers";
import { administersCustomer, administersEverything, multiCustomer } from "@/lib/me";
import { SITES_PATH } from "@/lib/routes";

import styles from "./RelayList.module.css";
import { RemovePeer } from "./RemovePeer";
import { NewRelayKey } from "./TokensAdmin";

/** Up to this many sites, a segmented control; more take a select. */
const SEGMENTS = 5;

/** Relays › Add a relay: pick the site, get the one-line command (ADR-0066). */
export function AddRelay({ me, onDone }: { me: Me; onDone: () => void }) {
  const [sites, setSites] = useState<Site[] | null>(null);
  const [siteId, setSiteId] = useState("");
  const [created, setCreated] = useState<CreatedInstallKey | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    const controller = new AbortController();
    api
      .sites(controller.signal)
      .then(({ sites }) => setSites(sites.filter((site) => administersCustomer(me, site.customer_id))))
      .catch((e: unknown) => {
        if (!controller.signal.aborted) setError(t("relays.add.loadFailed", { error: describeError(e) }));
      });
    return () => controller.abort();
  }, [me]);

  const chosen = siteId || (sites?.[0]?.id ?? "");

  async function submit(event: FormEvent) {
    event.preventDefault();
    setBusy(true);
    setError(null);
    try {
      setCreated(await api.createInstallKey({ role: "relay", site_id: chosen, require_approval: false }));
    } catch (e) {
      setError(t("relays.add.createFailed", { error: describeError(e) }));
    } finally {
      setBusy(false);
    }
  }

  if (created) {
    return <NewRelayKey installKey={created} editable={administersEverything(me)} onDone={onDone} />;
  }
  const label = (site: Site) => placeLabel(site.customer_name, site.name, multiCustomer(me));
  return (
    <FormCard title={t("relays.add.title")} onSubmit={submit}>
      {sites?.length === 0 ? (
        <p className={styles.formNote}>
          {rich("relays.add.noSite", { link: <Link href={SITES_PATH}>{t("relays.add.createSite")}</Link> })}
        </p>
      ) : sites && sites.length <= SEGMENTS ? (
        <FieldGroup label={t("relays.add.site")}>
          <SegmentedControl
            label={t("relays.add.site")}
            value={chosen}
            onChange={setSiteId}
            options={sites.map((site) => ({ value: site.id, label: label(site) }))}
          />
        </FieldGroup>
      ) : (
        <Field label={t("relays.add.site")}>
          <select className={fieldClass} value={chosen} onChange={(e) => setSiteId(e.target.value)} disabled={!sites}>
            {sites?.map((site) => (
              <option key={site.id} value={site.id}>
                {label(site)}
              </option>
            ))}
          </select>
        </Field>
      )}
      {sites && sites.length > 0 && <p className={styles.formNote}>{t("relays.add.note")}</p>}
      {error && (
        <p className={fleet.error} role="alert">
          {error}
        </p>
      )}
      <FormActions>
        {sites && sites.length > 0 && (
          <Button variant="k" type="submit" disabled={busy}>
            {t("relays.add.show")}
          </Button>
        )}
        <Button variant="ghost" onClick={onDone}>
          {t("relays.cancel")}
        </Button>
      </FormActions>
    </FormCard>
  );
}

/** Addresses typed into the "Another address" field, split on spaces and commas. */
const split = (text: string) => text.split(/[\s,]+/).filter(Boolean);

/**
 * What a waiting relay reported, for an administrator to confirm. A name
 * goes on its certificate only from here, and agents then trust whoever
 * holds that name (ADR-0066), so the address it joined from stands next to
 * them, and a name can be left out, or added when agents use another. A
 * relay nobody knows is removed from here.
 */
export function ConfirmRelayNames({
  relay,
  onConfirmed,
  onRemoved,
}: {
  relay: Relay;
  onConfirmed: () => void;
  onRemoved: () => void;
}) {
  const titleId = useId();
  const otherId = useId();
  const reported = relay.pending_names ?? [];
  const [added, setAdded] = useState<string[]>([]);
  const [left, setLeft] = useState<string[]>([]);
  const [other, setOther] = useState("");
  const [removing, setRemoving] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const listed = [...reported, ...added.filter((name) => !reported.includes(name))];
  const names = [...listed.filter((name) => !left.includes(name)), ...split(other).filter((name) => !listed.includes(name))];

  function add() {
    const typed = split(other).filter((name) => !listed.includes(name));
    setAdded([...added, ...typed]);
    setOther("");
  }

  async function submit(event: FormEvent) {
    event.preventDefault();
    setBusy(true);
    setError(null);
    try {
      await api.confirmRelayNames(relay.id, names);
      onConfirmed();
    } catch (e) {
      setError(t("relays.confirm.failed", { error: describeError(e) }));
    } finally {
      setBusy(false);
    }
  }

  return (
    <Card look="warn">
      <form className={styles.confirmForm} onSubmit={submit} aria-labelledby={titleId}>
        <div>
          <h2 id={titleId} className={styles.confirmTitle}>
            <Dot tone="warn" />
            {t("relays.confirm.title", { name: relay.peer_id })}
          </h2>
          <p className={styles.confirmNote}>
            {relay.pending_source
              ? rich("relays.confirm.joinedFrom", {
                  site: relay.site_name,
                  source: <span className={fleet.mono}>{relay.pending_source}</span>,
                })
              : t("relays.confirm.joined", { site: relay.site_name })}
          </p>
        </div>
        <fieldset className={styles.addresses}>
          <legend className={styles.addressesTitle}>{t("relays.confirm.addresses")}</legend>
          {listed.map((name) => (
            <label key={name} className={styles.address}>
              <input
                type="checkbox"
                checked={!left.includes(name)}
                onChange={(e) => setLeft(e.target.checked ? left.filter((n) => n !== name) : [...left, name])}
              />
              <span className={cx(fleet.mono, styles.addressName)}>{name}</span>
              {name === relay.pending_source && <span className={fleet.muted}>{t("relays.confirm.usedAtInstall")}</span>}
            </label>
          ))}
          <div className={styles.another}>
            <input
              id={otherId}
              className={cx(fieldClass, styles.anotherField)}
              value={other}
              onChange={(e) => setOther(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter" && other.trim() !== "") {
                  e.preventDefault();
                  add();
                }
              }}
              aria-label={t("relays.confirm.another")}
              placeholder={t("relays.confirm.anotherPlaceholder")}
              spellCheck={false}
              autoCapitalize="none"
            />
            <Button onClick={add} disabled={other.trim() === ""}>
              {t("relays.confirm.addAddress")}
            </Button>
          </div>
        </fieldset>
        {error && (
          <p className={fleet.error} role="alert">
            {error}
          </p>
        )}
        <div className={styles.confirmActions}>
          {removing ? (
            <RemovePeer kind="relays" id={relay.id} name={relay.peer_id} onRemoved={onRemoved} onClose={() => setRemoving(false)} />
          ) : (
            <Button variant="danger" onClick={() => setRemoving(true)}>
              {t("relays.confirm.remove")}
            </Button>
          )}
          <Button variant="k" type="submit" disabled={busy || names.length === 0}>
            {t("relays.confirm.submit")}
          </Button>
        </div>
      </form>
    </Card>
  );
}
