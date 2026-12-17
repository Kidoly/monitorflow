"use client";

import { type FormEvent, useCallback, useEffect, useState } from "react";

import { Card, RowList } from "@/components/fleetSettings/ui/Card";
import { DropZone } from "@/components/fleetSettings/ui/DropZone";
import { BackButton, Field, FieldGroup, FormActions, FormCard } from "@/components/fleetSettings/ui/Form";
import fleet from "@/components/fleetSettings/Fleet.module.css";
import { t } from "@/i18n";
import {
  type Customer,
  type SnmpLookup,
  type SnmpLookupEntry,
  type SnmpMib,
  type SnmpOfferedLookup,
  type SnmpState,
  api,
  describeError,
} from "@/lib/api";
import { isAdministrator, modifiesCustomer, multiCustomer, useMe } from "@/lib/me";
import { usePolledData } from "@/lib/usePolledData";
import { Button, fieldClass } from "@/components/ui/Button";
import { cx } from "@/components/ui/cx";
import { InlineConfirm } from "@/components/ui/InlineConfirm";
import { Banner, NoPermission, PageHeader } from "@/components/ui/PageState";
import { Label } from "@/components/ui/StatusLabel";
import { TabPanel, Tabs } from "@/components/ui/Tabs";
import { formatExact } from "@/components/ui/time";

import styles from "./SnmpLibrary.module.css";

/** Most MIB files one upload takes, as the API does. */
const MAX_FILES = 20;
/** Largest MIB file, as the API takes it. */
const MAX_FILE_BYTES = 1 << 20;
/** Values shown as chips in a lookup's row; more read "+3". */
const CHIPS = 5;

const STATES: SnmpState[] = ["ok", "warning", "critical"];

const stateWord = (state: SnmpState) => t(`snmp.state.${state}` as "snmp.state.ok");
const stateTone = (state: SnmpState) => (state === "ok" ? "ok" : state === "warning" ? "warn" : "bad");

/** What an entry matches: `1`, `10..19` or `“on”`. */
function matchText(e: SnmpLookupEntry): string {
  return e.text !== undefined ? `“${e.text}”` : e.max !== undefined ? `${e.value}..${e.max}` : String(e.value);
}

/** "1 = OK, 2 = Warning, 3 = Failed". */
export function entriesText(entries: SnmpLookupEntry[]): string {
  const shown = entries.slice(0, 6).map((e) => `${matchText(e)} = ${e.name}`);
  return entries.length > 6 ? `${shown.join(", ")}, …` : shown.join(", ");
}

/** "Remove <name>" in a row, confirmed in place. */
export function RemoveButton({
  name,
  title,
  failed,
  onConfirm,
}: {
  name: string;
  title: string;
  /** Words a refusal; the usual "could not" by default. */
  failed?: (error: string) => string;
  onConfirm: () => Promise<void>;
}) {
  return (
    <InlineConfirm
      trigger={t("snmp.remove")}
      triggerName={`${t("snmp.remove")} ${name}`}
      triggerVariant="ghost"
      layout="row"
      title={title}
      consequence=""
      confirmLabel={`${t("snmp.remove")} ${name}`}
      describeError={failed && ((e) => failed(describeError(e)))}
      onConfirm={onConfirm}
    />
  );
}

/** Whose lookup or MIB it is, for someone who sees several customers. */
function CustomerSelect({
  customers,
  value,
  onChange,
}: {
  customers: Customer[];
  value: string;
  onChange: (id: string) => void;
}) {
  return (
    <Field label={t("snmp.lookups.customer")}>
      <select className={fieldClass} value={value} onChange={(e) => onChange(e.target.value)}>
        {customers.map((c) => (
          <option key={c.id} value={c.id}>
            {c.name}
          </option>
        ))}
      </select>
    </Field>
  );
}

/** One entry as the form holds it: what it matches as typed, its name and its state. */
interface EntryForm {
  /** `1`, `10..19`, or a text, in quotes when it looks like a number. */
  match: string;
  name: string;
  state: SnmpState;
}

const NEW_ENTRY: EntryForm = { match: "", name: "", state: "ok" };

const entryForm = (e: SnmpLookupEntry): EntryForm => ({ match: matchText(e), name: e.name, state: e.state });

/** The entries of the form, or the number of the first one that does not read. */
export function entriesOf(forms: EntryForm[]): SnmpLookupEntry[] | number {
  const out: SnmpLookupEntry[] = [];
  for (const [i, f] of forms.entries()) {
    const name = f.name.trim();
    const match = f.match.trim();
    if (name === "" || match === "") return i + 1;
    const quoted = /^["“](.*)["”]$/.exec(match);
    const range = /^(-?\d+)\s*\.\.\s*(-?\d+)$/.exec(match);
    if (quoted) {
      out.push({ text: quoted[1]!, name, state: f.state });
    } else if (/^-?\d+$/.test(match)) {
      out.push({ value: Number(match), name, state: f.state });
    } else if (range) {
      const [value, max] = [Number(range[1]), Number(range[2])];
      if (max < value) return i + 1;
      out.push({ value, max, name, state: f.state });
    } else if (/^-?\d/.test(match)) {
      // "1.5" or "1..": a number typed wrong, not a text.
      return i + 1;
    } else {
      out.push({ text: match, name, state: f.state });
    }
  }
  return out;
}

/** A state select tinted with its state. */
function StateSelect({ value, onChange, label }: { value: SnmpState; onChange: (state: SnmpState) => void; label: string }) {
  return (
    <select className={cx(fieldClass, styles[`state-${value}`])} value={value} aria-label={label} onChange={(e) => onChange(e.target.value as SnmpState)}>
      {STATES.map((s) => (
        <option key={s} value={s}>
          {stateWord(s)}
        </option>
      ))}
    </select>
  );
}

/** New lookup or Change, in place of the page (mockup FormSnmp). */
function LookupForm({
  initial,
  customers,
  onDone,
  onCancel,
}: {
  initial: { id?: string; name: string; entries: SnmpLookupEntry[]; otherwise: SnmpState };
  customers: Customer[] | null;
  onDone: () => void;
  onCancel: () => void;
}) {
  const [name, setName] = useState(initial.name);
  const [entries, setEntries] = useState<EntryForm[]>(initial.entries.length ? initial.entries.map(entryForm) : [NEW_ENTRY]);
  const [otherwise, setOtherwise] = useState<SnmpState>(initial.otherwise);
  const [customer, setCustomer] = useState(customers?.[0]?.id ?? "");
  const [problem, setProblem] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const setEntry = (i: number, patch: Partial<EntryForm>) => setEntries((all) => all.map((e, j) => (j === i ? { ...e, ...patch } : e)));

  async function submit(event: FormEvent) {
    event.preventDefault();
    if (name.trim() === "") return setProblem(t("snmp.lookups.error.name"));
    const checked = entriesOf(entries);
    if (typeof checked === "number") return setProblem(t("snmp.lookups.error.entry", { n: checked }));
    setBusy(true);
    setProblem(null);
    const body = { name: name.trim(), entries: checked, otherwise, ...(customers && !initial.id && customer && { customer_id: customer }) };
    try {
      if (initial.id) await api.updateSnmpLookup(initial.id, body);
      else await api.createSnmpLookup(body);
      onDone();
    } catch (e) {
      setProblem(t("snmp.lookups.failed", { error: describeError(e) }));
      setBusy(false);
    }
  }

  return (
    <FormCard
      title={initial.id ? t("snmp.lookups.editTitle", { name: initial.name }) : t("snmp.lookups.newTitle")}
      onSubmit={(e) => void submit(e)}
      noValidate
    >
      {customers && !initial.id && <CustomerSelect customers={customers} value={customer} onChange={setCustomer} />}
      <Field label={t("snmp.lookups.name")}>
        <input
          className={fieldClass}
          value={name}
          maxLength={64}
          placeholder={t("snmp.lookups.namePlaceholder")}
          onChange={(e) => setName(e.target.value)}
        />
      </Field>
      <FieldGroup label={t("snmp.lookups.entries")} hint={t("snmp.lookups.matchHint")}>
        <div className={styles.entries}>
          {entries.map((entry, i) => (
            <div key={i} className={styles.entry}>
              <input
                className={cx(fieldClass, fleet.mono)}
                inputMode="text"
                value={entry.match}
                aria-label={t("snmp.lookups.entry", { n: i + 1 })}
                onChange={(e) => setEntry(i, { match: e.target.value })}
              />
              <input
                className={fieldClass}
                value={entry.name}
                maxLength={64}
                aria-label={t("snmp.lookups.entryName", { n: i + 1 })}
                onChange={(e) => setEntry(i, { name: e.target.value })}
              />
              <StateSelect value={entry.state} label={t("snmp.lookups.entryState", { n: i + 1 })} onChange={(state) => setEntry(i, { state })} />
              {entries.length > 1 ? (
                <Button
                  variant="ghost"
                  className={styles.drop}
                  aria-label={t("snmp.lookups.removeEntry", { n: i + 1 })}
                  onClick={() => setEntries((all) => all.filter((_, j) => j !== i))}
                >
                  ×
                </Button>
              ) : (
                <span aria-hidden="true" />
              )}
            </div>
          ))}
        </div>
        {entries.length < 100 && (
          <Button size="small" className={styles.addEntry} onClick={() => setEntries((all) => [...all, NEW_ENTRY])}>
            {t("snmp.lookups.addEntry")}
          </Button>
        )}
      </FieldGroup>
      <Field label={t("snmp.lookups.otherwise")}>
        <StateSelect value={otherwise} label={t("snmp.lookups.otherwise")} onChange={setOtherwise} />
      </Field>
      {problem && (
        <p className={fleet.error} role="alert">
          {problem}
        </p>
      )}
      <FormActions>
        <Button variant="k" type="submit" disabled={busy}>
          {busy ? t("snmp.saving") : t("snmp.lookups.save")}
        </Button>
        <Button variant="ghost" onClick={onCancel} disabled={busy}>
          {t("snmp.cancel")}
        </Button>
      </FormActions>
    </FormCard>
  );
}

/** The MIB files' drop box, with whose they are when the user sees several customers. */
function Upload({ customers, onUploaded }: { customers: Customer[] | null; onUploaded: (offered: SnmpOfferedLookup[], added: SnmpMib[]) => void }) {
  const [customer, setCustomer] = useState(customers?.[0]?.id ?? "");
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);

  async function upload(files: File[]) {
    if (files.length > MAX_FILES) return setProblem(t("snmp.mibs.tooMany", { count: MAX_FILES }));
    const big = files.find((f) => f.size > MAX_FILE_BYTES);
    if (big) return setProblem(t("snmp.mibs.tooBig", { name: big.name }));
    setBusy(true);
    setProblem(null);
    try {
      const texts = await Promise.all(files.map(async (f) => ({ name: f.name, text: await f.text() })));
      const result = await api.uploadSnmpMibs({ files: texts, ...(customers && customer && { customer_id: customer }) });
      onUploaded(result.offered_lookups, result.mibs);
    } catch (e) {
      setProblem(t("snmp.mibs.failed", { error: describeError(e) }));
    } finally {
      setBusy(false);
    }
  }

  return (
    <>
      {customers && <CustomerSelect customers={customers} value={customer} onChange={setCustomer} />}
      <DropZone
        title={busy ? t("snmp.mibs.uploading") : t("snmp.mibs.drop")}
        hint={t("snmp.mibs.uploadHint", { count: MAX_FILES })}
        label={t("snmp.mibs.upload")}
        accept=".mib,.my,.txt,.smi,text/plain"
        multiple
        disabled={busy}
        onFiles={(files) => void upload(files)}
      />
      {problem && (
        <p className={fleet.error} role="alert">
          {problem}
        </p>
      )}
    </>
  );
}

/** "True or false (TruthValue)": the name, and the MIB type a built-in one comes from. */
function splitName(lookup: SnmpLookup): { name: string; mib: string | null } {
  const found = lookup.builtin ? /^(.*) \(([A-Za-z0-9-]+)\)$/.exec(lookup.name) : null;
  return found ? { name: found[1]!, mib: found[2]! } : { name: lookup.name, mib: null };
}

/** One lookup: its name, its values as chips, the checks using it and, for one's own, Change and Remove. */
function LookupRow({ lookup, onEdit, onRemoved }: { lookup: SnmpLookup; onEdit: () => void; onRemoved: () => void }) {
  const { name, mib } = splitName(lookup);
  const shown = lookup.entries.length > CHIPS ? lookup.entries.slice(0, CHIPS - 1) : lookup.entries;
  const more = lookup.entries.length - shown.length;
  return (
    <li className={styles.row}>
      <div className={styles.lookupName}>
        <div className={styles.name}>{name}</div>
        {(mib || lookup.builtin) && (
          <div className={styles.origin}>
            {mib && <span className={styles.mib}>{mib}</span>}
            {lookup.builtin && <span className={styles.small}>{t("snmp.lookups.builtinWord")}</span>}
          </div>
        )}
      </div>
      <div className={styles.chips} aria-label={entriesText(lookup.entries)}>
        {shown.map((e, i) => (
          <span key={i} className={styles.chip} aria-hidden="true">
            {matchText(e)} {e.name}
          </span>
        ))}
        {more > 0 && (
          <span className={styles.chip} aria-hidden="true">
            +{more}
          </span>
        )}
        {lookup.otherwise !== "warning" && (
          <Label tone={stateTone(lookup.otherwise)}>{t("snmp.lookups.otherwiseIs", { state: stateWord(lookup.otherwise) })}</Label>
        )}
      </div>
      <span className={styles.count}>{t("snmp.lookups.checks", { count: lookup.used_by })}</span>
      {lookup.can_change && (
        <span className={styles.actions}>
          <Button variant="ghost" size="small" onClick={onEdit} aria-label={`${t("snmp.edit")} ${lookup.name}`}>
            {t("snmp.edit")}
          </Button>
          <RemoveButton
            name={lookup.name}
            title={t("snmp.lookups.removeConfirm", { name: lookup.name })}
            failed={(error) => t("snmp.lookups.removeFailed", { error })}
            onConfirm={async () => {
              await api.deleteSnmpLookup(lookup.id);
              onRemoved();
            }}
          />
        </span>
      )}
    </li>
  );
}

/** One MIB module: its file, how many objects it names, when it came, and Remove. */
function MibRow({ mib, onRemoved }: { mib: SnmpMib; onRemoved: () => void }) {
  return (
    <li className={styles.row}>
      <div className={styles.lookupName}>
        <div className={cx(styles.name, fleet.mono)}>{mib.module}</div>
        <div className={styles.origin}>
          <span className={styles.small}>{mib.file_name}</span>
        </div>
      </div>
      <span className={styles.facts}>
        {t("snmp.mibs.objectCount", { count: mib.objects })} · {t("snmp.mibs.uploadedOn", { when: formatExact(new Date(mib.uploaded_at)).slice(0, 16) })}
      </span>
      {mib.can_change && (
        <span className={styles.actions}>
          <RemoveButton
            name={mib.module}
            title={t("snmp.mibs.removeConfirm", { module: mib.module })}
            onConfirm={async () => {
              await api.deleteSnmpMib(mib.id);
              onRemoved();
            }}
          />
        </span>
      )}
    </li>
  );
}

type Editing = { id?: string; name: string; entries: SnmpLookupEntry[]; otherwise: SnmpState };

/**
 * Settings › SNMP (ADR-0157): the built-in lookups and the customer's own,
 * and the MIB files that name its devices' objects, on two tabs. New lookup
 * and Change open the form in place of the page.
 */
export function SnmpLibraryPage() {
  const me = useMe();
  const lookupsFetcher = useCallback((signal: AbortSignal) => api.snmpLookups(signal), []);
  const mibsFetcher = useCallback((signal: AbortSignal) => api.snmpMibs(signal), []);
  const lookups = usePolledData(lookupsFetcher);
  const mibs = usePolledData(mibsFetcher);
  const several = multiCustomer(me);
  const [customers, setCustomers] = useState<Customer[] | null>(null);
  const [tab, setTab] = useState<"lookups" | "mibs">("lookups");
  // null: closed; else the lookup to make or change.
  const [editing, setEditing] = useState<Editing | null>(null);
  const [offered, setOffered] = useState<SnmpOfferedLookup[]>([]);
  const [added, setAdded] = useState<SnmpMib[] | null>(null);
  useEffect(() => {
    if (!several) return;
    const controller = new AbortController();
    api.customers(controller.signal).then(
      (r) => setCustomers(r.customers.filter((c) => modifiesCustomer(me, c.id))),
      () => setCustomers([]),
    );
    return () => controller.abort();
  }, [several, me]);
  if (!me || !isAdministrator(me)) {
    return <NoPermission title={t("snmp.lookups.needAdmin")}>{t("snmp.lookups.needAdminBody")}</NoPermission>;
  }
  const refresh = () => {
    lookups.refresh();
    mibs.refresh();
  };

  if (editing) {
    return (
      <div className={cx(fleet.page, fleet.narrow)}>
        <BackButton onClick={() => setEditing(null)}>{t("snmp.library.title")}</BackButton>
        <LookupForm
          initial={editing}
          customers={several ? customers : null}
          onDone={() => {
            setEditing(null);
            setTab("lookups");
            refresh();
          }}
          onCancel={() => setEditing(null)}
        />
      </div>
    );
  }

  const lookupList = lookups.data?.lookups;
  const mibList = mibs.data?.mibs;
  return (
    <div className={fleet.page}>
      <PageHeader
        title={t("snmp.library.title")}
        actions={
          <Button variant="k" onClick={() => setEditing({ name: "", entries: [], otherwise: "warning" })}>
            {t("snmp.lookups.new")}
          </Button>
        }
        sub={<p className={fleet.description}>{t("snmp.library.note")}</p>}
      />
      {Boolean(lookups.error || mibs.error) && !(lookups.data && mibs.data) && (
        <Banner tone="warn">{t("snmp.library.loadFailed", { error: describeError(lookups.error ?? mibs.error) })}</Banner>
      )}
      <Tabs
        idBase="snmp"
        label={t("snmp.library.title")}
        selected={tab}
        onSelect={(id) => setTab(id as "lookups" | "mibs")}
        tabs={[
          { id: "lookups", label: t("snmp.lookups.title"), extra: lookupList?.length },
          { id: "mibs", label: t("snmp.mibs.title"), extra: mibList?.length },
        ]}
      />
      {tab === "lookups" ? (
        <TabPanel idBase="snmp" id="lookups">
          <Card flush aria-label={t("snmp.lookups.title")}>
            <p className={styles.note}>
              {t("snmp.lookups.otherwiseNote")} <span className={styles.warn}>{t("snmp.lookups.otherwiseWarning")}</span>.
            </p>
            {lookupList && (
              <RowList>
                {lookupList.map((l) => (
                  <LookupRow key={l.id} lookup={l} onEdit={() => setEditing(l)} onRemoved={refresh} />
                ))}
              </RowList>
            )}
          </Card>
        </TabPanel>
      ) : (
        <TabPanel idBase="snmp" id="mibs">
          <div className={styles.panel}>
            <Upload
              customers={several ? customers : null}
              onUploaded={(found, modules) => {
                setOffered(found);
                setAdded(modules);
                refresh();
              }}
            />
            {added && (
              <p className={fleet.status} role="status">
                {t("snmp.mibs.added", { modules: added.map((m) => m.module).join(", ") })}
              </p>
            )}
            {offered.length > 0 && (
              <Card flush title={t("snmp.mibs.offered")} level={3}>
                <RowList>
                  {offered.slice(0, 20).map((o) => (
                    <li key={`${o.module}/${o.name}`} className={styles.row}>
                      <div className={styles.lookupName}>
                        <div className={styles.name}>{o.name}</div>
                        <div className={styles.origin}>
                          <span className={styles.mib}>{o.module}</span>
                        </div>
                      </div>
                      <span className={styles.facts}>{entriesText(o.entries)}</span>
                      <span className={styles.actions}>
                        <Button
                          size="small"
                          onClick={() => setEditing({ name: o.name, entries: o.entries, otherwise: "warning" })}
                          aria-label={t("snmp.mibs.makeLookupOf", { name: o.name })}
                        >
                          {t("snmp.mibs.makeLookup")}
                        </Button>
                      </span>
                    </li>
                  ))}
                </RowList>
              </Card>
            )}
            {mibList && mibList.length > 0 && (
              <Card flush aria-label={t("snmp.mibs.title")}>
                <RowList>
                  {mibList.map((m) => (
                    <MibRow key={m.id} mib={m} onRemoved={refresh} />
                  ))}
                </RowList>
              </Card>
            )}
          </div>
        </TabPanel>
      )}
    </div>
  );
}
