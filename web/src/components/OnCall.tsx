"use client";

import Link from "next/link";
import { type CSSProperties, type FormEvent, type ReactNode, useCallback, useId, useState } from "react";

import { t } from "@/i18n";
import { dateLocale } from "@/i18n/locale";
import {
  type Contact,
  type ContactRequest,
  type FollowUpPolicyList,
  type OnCallPerson,
  type OnCallSchedule,
  type OnCallScheduleRequest,
  type OnCallTurn,
  api,
  describeError,
  isUnauthorized,
} from "@/lib/api";
import { isAdministrator, multiCustomer, useMe, useMultiCustomer } from "@/lib/me";
import { channelScopes, scopeValue } from "@/lib/notifications";
import {
  WEEKDAYS,
  browserTimeZone,
  formatWhen,
  gaps,
  handoffRule,
  move,
  names,
  onCallNext,
  onCallNow,
  placePolicy,
  stepsNaming,
  placeName,
  problemText,
  timeZones,
  toLocalInput,
  weekdayName,
  who,
} from "@/lib/onCall";
import { MOBILE_PHONE_PATH } from "@/lib/mobile";
import { useScope } from "@/lib/scope";
import { fromLocalInput } from "@/lib/silences";
import { sendErrorText } from "@/lib/sendError";
import { usePolledData } from "@/lib/usePolledData";
import { minutesText, stepRequest } from "@/lib/followUp";
import { Button, buttonClass, fieldClass } from "@/components/ui/Button";
import { cx } from "@/components/ui/cx";
import { InlineConfirm } from "@/components/ui/InlineConfirm";
import { Page } from "@/components/ui/Page";
import { Banner, ErrorState, PageHeader, RefreshLine, StaleBanner } from "@/components/ui/PageState";
import { Label } from "@/components/ui/StatusLabel";

import admin from "./AdminPages.module.css";
import { loadPlaces, urlHost } from "./adminParts";
import { FollowUpSection, administratorsWait } from "./FollowUp";
import { CHAT, chatHelp } from "./NotificationsAdmin";
import styles from "./OnCall.module.css";

type Also = NonNullable<Contact["kind"]> | "";

/** The ways a person is reached besides email: "Slack", "a webhook to hooks.example.com". */
function contactWays(contact: Contact): string[] {
  return [
    contact.email,
    contact.kind &&
      (contact.kind === "webhook" ? t("onCall.contact.webhookTo", { host: urlHost(contact.settings?.url) }) : CHAT[contact.kind].name),
  ].filter((way): way is string => Boolean(way));
}

/** "alice@example.com and Slack": how the signed-in user is reached, in a sentence. */
function described(contact: Contact): string {
  const ways = contactWays(contact);
  return ways.length === 2 ? t("onCall.contact.both", { first: ways[0]!, second: ways[1]! }) : (ways[0] ?? "");
}

/**
 * How the signed-in user is reached when on call, their own and nobody
 * else's: an email field, the other ways as pills (one at a time), Save
 * and a test alert, as in the mockup's "Comment vous joindre".
 */
function ContactSection({ contact, error, onSaved }: { contact: Contact | null; error: unknown; onSaved: () => void }) {
  return (
    <section className={styles.card} aria-labelledby="contact-title">
      <div>
        <h2 id="contact-title" className={styles.cardTitle}>
          {t("onCall.contact.title")}
        </h2>
        <p className={styles.help}>{t("onCall.contact.intro")}</p>
      </div>
      {!contact && error !== null ? (
        <p role="alert">{describeError(error)}</p>
      ) : (
        contact && <ContactForm contact={contact} onSaved={onSaved} />
      )}
    </section>
  );
}

function ContactForm({ contact, onSaved }: { contact: Contact; onSaved: () => void }) {
  const [email, setEmail] = useState(contact.email ?? "");
  const [also, setAlso] = useState<Also>(contact.kind ?? "");
  const [url, setUrl] = useState(contact.kind === "webhook" ? (contact.settings?.url ?? "") : "");
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState<{ tone: "ok" | "bad"; text: string } | null>(null);
  const alsoId = useId();
  const savedChat = contact.kind && contact.kind !== "webhook" && contact.kind === also && contact.has_secret;
  const reached = Boolean(contact.email || contact.kind);
  const kinds: Exclude<Also, "">[] = [...(Object.keys(CHAT) as (keyof typeof CHAT)[]), "webhook"];

  async function save(event: FormEvent) {
    event.preventDefault();
    setBusy(true);
    setMessage(null);
    const body: ContactRequest = {
      email: email.trim() || null,
      kind: also || null,
      settings: also === "webhook" ? { url } : also ? {} : null,
      secret: also && also !== "webhook" ? url || null : null,
    };
    try {
      await api.setContact(body);
      if (also !== "webhook") setUrl("");
      setMessage({ tone: "ok", text: t("onCall.contact.saved") });
      onSaved();
    } catch (e) {
      setMessage({ tone: "bad", text: describeError(e) });
    } finally {
      setBusy(false);
    }
  }

  async function test() {
    setBusy(true);
    setMessage(null);
    try {
      const { results } = await api.testContact();
      const failed = results.filter((r) => !r.ok);
      setMessage(
        failed.length === 0
          ? { tone: "ok", text: t("onCall.contact.testSent") }
          : { tone: "bad", text: failed.map((r) => sendErrorText(r.error ?? "")).join(" ") },
      );
      onSaved();
    } catch (e) {
      setMessage({ tone: "bad", text: describeError(e) });
    } finally {
      setBusy(false);
    }
  }

  const phones = contact.phones ? t("onCall.contact.phones", { count: contact.phones }) : t("onCall.contact.noPhone");
  return (
    <form className={styles.contact} onSubmit={(e) => void save(e)} aria-labelledby="contact-title">
      <div className={styles.contactFields}>
        <label className={cx(admin.field, styles.email)}>
          {t("onCall.contact.email")}
          <input
            className={cx(fieldClass, !reached && styles.missing)}
            type="email"
            autoComplete="email"
            value={email}
            placeholder="you@example.com"
            onChange={(e) => setEmail(e.target.value)}
          />
        </label>
        <div className={styles.ways}>
          <span id={alsoId} className={styles.waysLabel}>
            {t("onCall.contact.also")}
          </span>
          <div className={styles.pills} role="group" aria-labelledby={alsoId}>
            {kinds.map((kind) => (
              <button
                key={kind}
                type="button"
                className={styles.pill}
                aria-pressed={also === kind}
                onClick={() => {
                  setAlso(also === kind ? "" : kind);
                  setUrl(kind === "webhook" && contact.kind === "webhook" ? (contact.settings?.url ?? "") : "");
                }}
              >
                {kind === "webhook" ? t("onCall.contact.webhook") : CHAT[kind].name}
              </button>
            ))}
            <Link href={MOBILE_PHONE_PATH} className={styles.pill} title={phones}>
              {t("onCall.contact.phone")}
              {contact.phones ? <span className={styles.pillCount}>{contact.phones}</span> : null}
              <span className="visually-hidden">: {phones}</span>
            </Link>
          </div>
        </div>
      </div>
      {also && (
        <label className={admin.field}>
          {also === "webhook" ? t("onCall.contact.url") : t("onCall.contact.chatUrl", { service: CHAT[also].name })}
          <input
            className={fieldClass}
            type={also === "webhook" ? "url" : "password"}
            autoComplete={also === "webhook" ? "off" : "new-password"}
            value={url}
            placeholder={savedChat ? t("onCall.contact.savedUrl") : also === "webhook" ? "https://…" : CHAT[also].placeholder}
            onChange={(e) => setUrl(e.target.value)}
          />
          <span className={admin.fieldNote}>
            {also === "webhook" ? t("onCall.contact.webhookNote") : t("onCall.contact.chatNote", { help: chatHelp(also) })}
          </span>
        </label>
      )}
      {reached && <p className={styles.help}>{t("onCall.contact.by", { how: described(contact) })}</p>}
      <div className={styles.buttons}>
        <Button type="submit" variant="k" disabled={busy}>
          {busy ? t("onCall.saving") : t("onCall.save")}
        </Button>
        <Button disabled={busy || !reached} onClick={() => void test()}>
          {t("onCall.contact.sendTest")}
        </Button>
        {contact.last_error && <Label tone="bad">{sendErrorText(contact.last_error)}</Label>}
      </div>
      {message && (
        <p role={message.tone === "bad" ? "alert" : "status"} className={message.tone === "bad" ? styles.bad : styles.ok}>
          {message.text}
        </p>
      )}
    </form>
  );
}

const DAY_MS = 86_400_000;
/** Days the schedule's strip shows, from this week's Monday. */
const STRIP_DAYS = 14;

/** Monday 00:00 of the week of `now`, local time. */
export function weekStart(now: Date): Date {
  const day = new Date(now.getFullYear(), now.getMonth(), now.getDate());
  day.setDate(day.getDate() - ((day.getDay() + 6) % 7));
  return day;
}

/** "Mon 09:00", "lun. 09:00": a hand-off on the strip. */
function shortWhen(date: Date): string {
  return date.toLocaleString(dateLocale(), { weekday: "short", hour: "2-digit", minute: "2-digit", hourCycle: "h23" });
}

/** One turn on the strip; `person` picks its colour. */
interface Bar {
  key: string;
  who: string;
  start: number;
  end: number;
  person: number;
  gap?: boolean;
}

/**
 * Two weeks from this week's Monday, a lane per place of a turn: who is on
 * call, from when to when, each person in a colour of their own. Dashed
 * for a preview.
 */
function TurnStrip({ label, lanes, now, preview }: { label: string; lanes: Bar[][]; now: Date; preview?: boolean }) {
  const start = weekStart(now);
  const days = Array.from({ length: STRIP_DAYS }, (_, i) => new Date(start.getFullYear(), start.getMonth(), start.getDate() + i));
  const from = start.getTime();
  const to = new Date(start.getFullYear(), start.getMonth(), start.getDate() + STRIP_DAYS).getTime();
  const at = (ms: number) => ((Math.min(Math.max(ms, from), to) - from) / (to - from)) * 100;
  const today = now.toDateString();
  return (
    <div className={styles.strip} role="group" aria-label={label}>
      <div className={styles.days} aria-hidden="true">
        {days.map((day) => (
          <span key={day.getTime()} className={day.toDateString() === today ? styles.today : undefined}>
            <span className={styles.weekday}>{day.toLocaleDateString(dateLocale(), { weekday: "short" })} </span>
            {day.getDate()}
          </span>
        ))}
      </div>
      {lanes.map((bars, lane) => (
        <div key={lane} className={styles.lane}>
          {bars
            .filter((bar) => bar.end > from && bar.start < to)
            .map((bar) => {
              const text = `${bar.who} · ${t("onCall.turns.when", { from: shortWhen(new Date(bar.start)), until: shortWhen(new Date(bar.end)) })}`;
              return (
                <span
                  key={bar.key}
                  className={cx(styles.bar, preview && styles.barPreview, bar.gap && styles.barGap)}
                  style={{ left: `${at(bar.start)}%`, width: `${at(bar.end) - at(bar.start)}%`, "--zone": `var(--zone-${(bar.person % 8) + 1})` } as CSSProperties}
                  title={text}
                >
                  {text}
                </span>
              );
            })}
        </div>
      ))}
      {lanes.length > 0 && <span className={styles.stripNow} style={{ left: `${at(now.getTime())}%` }} aria-hidden="true" />}
    </div>
  );
}

/** The strip's lanes of a schedule: one per place of a turn. */
function scheduleLanes(schedule: OnCallSchedule): Bar[][] {
  const order = schedule.members.map((m) => m.user_id);
  const seats = Math.max(1, schedule.people_per_turn);
  return Array.from({ length: seats }, (_, seat) =>
    schedule.turns
      .filter((turn) => turn.seat === seat)
      .map((turn) => ({
        key: `${turn.seat}-${turn.starts_at}`,
        who: who(turn),
        start: Date.parse(turn.starts_at),
        end: Date.parse(turn.ends_at),
        person: Math.max(0, order.indexOf(turn.user_id)),
        gap: turn.problem !== null,
      })),
  );
}

/** "Someone else covers": a person and a period, prefilled with a turn. */
function CoverForm({
  schedule,
  turn,
  onDone,
  onCancel,
}: {
  schedule: OnCallSchedule;
  turn: OnCallTurn | null;
  onDone: () => void;
  onCancel: () => void;
}) {
  const { data } = usePolledData(
    useCallback(
      (signal: AbortSignal) => api.onCallPeople({ customer_id: schedule.site_id ? null : schedule.customer_id, site_id: schedule.site_id }, signal),
      [schedule.customer_id, schedule.site_id],
    ),
  );
  const now = new Date();
  const [user, setUser] = useState("");
  const places = onCallNow(schedule);
  const [seat, setSeat] = useState(turn?.seat ?? 0);
  const [from, setFrom] = useState(toLocalInput(turn ? new Date(Math.max(Date.parse(turn.starts_at), now.getTime())) : now));
  const [until, setUntil] = useState(toLocalInput(new Date(turn ? turn.ends_at : now.getTime() + 86_400_000)));
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const members = schedule.members.filter((m) => m.user_id && m.username) as { user_id: string; username: string }[];
  const people: { id: string; username: string }[] = [
    ...members.map((m) => ({ id: m.user_id, username: m.username })),
    ...(data?.people ?? []).filter((p) => !members.some((m) => m.user_id === p.id)),
  ].filter((p) => p.id !== turn?.user_id);

  async function submit(event: FormEvent) {
    event.preventDefault();
    const start = fromLocalInput(from);
    const end = fromLocalInput(until);
    if (!user || !end) return setError(t("onCall.cover.missing"));
    setBusy(true);
    setError(null);
    try {
      await api.addOnCallOverride(schedule.id, { user_id: user, seat, starts_at: start?.toISOString(), ends_at: end.toISOString() });
      onDone();
    } catch (e) {
      setError(describeError(e));
      setBusy(false);
    }
  }

  return (
    <form className={styles.form} onSubmit={(e) => void submit(e)} aria-label={t("onCall.cover.form")}>
      <div className={admin.formGrid}>
        <label className={admin.field}>
          {t("onCall.cover.who")}
          <select className={fieldClass} required value={user} onChange={(e) => setUser(e.target.value)}>
            <option value="" disabled>
              {t("onCall.choose")}
            </option>
            {people.map((p) => (
              <option key={p.id} value={p.id}>
                {p.username}
              </option>
            ))}
          </select>
          {turn?.username && <span className={admin.fieldNote}>{t("onCall.cover.insteadOf", { name: turn.username })}</span>}
        </label>
        {!turn && places.length > 1 && (
          <label className={admin.field}>
            {t("onCall.cover.whosePlace")}
            <select className={fieldClass} value={seat} onChange={(e) => setSeat(Number(e.target.value))}>
              {places.map((p) => (
                <option key={p.seat} value={p.seat}>
                  {who(p)}
                </option>
              ))}
            </select>
          </label>
        )}
        <label className={admin.field}>
          {t("onCall.from")}
          <input className={fieldClass} type="datetime-local" value={from} onChange={(e) => setFrom(e.target.value)} />
        </label>
        <label className={admin.field}>
          {t("onCall.until")}
          <input className={fieldClass} type="datetime-local" required value={until} onChange={(e) => setUntil(e.target.value)} />
        </label>
      </div>
      <div className={admin.formFoot}>
        <Button type="submit" variant="k" disabled={busy}>
          {busy ? t("onCall.saving") : t("onCall.cover.submit")}
        </Button>
        <Button onClick={onCancel} disabled={busy}>
          {t("onCall.cancel")}
        </Button>
        {error && (
          <p className={admin.formError} role="alert">
            {error}
          </p>
        )}
      </div>
    </form>
  );
}

/** Creating or editing a schedule: what it covers, who, in which order, and when hand-offs happen. */
function ScheduleForm({
  schedule,
  onSaved,
  onCancel,
}: {
  schedule?: OnCallSchedule;
  onSaved: () => void;
  onCancel: () => void;
}) {
  const me = useMe();
  const { data: places } = usePolledData(loadPlaces);
  const scopes = channelScopes(me, places?.customers ?? [], places?.sites ?? [], schedule);
  const [name, setName] = useState(schedule?.name ?? "");
  const [scope, setScope] = useState(schedule ? scopeValue(schedule) : "");
  const chosen = scopes.find((s) => s.value === scope) ?? (scopes.length === 1 ? scopes[0] : undefined);
  const [members, setMembers] = useState<{ id: string; username: string }[]>(
    (schedule?.members ?? []).flatMap((m) => (m.user_id && m.username ? [{ id: m.user_id, username: m.username }] : [])),
  );
  const [perTurn, setPerTurn] = useState(schedule?.people_per_turn ?? 1);
  const [followUpOnly, setFollowUpOnly] = useState(schedule?.follow_up_only ?? false);
  const [rotation, setRotation] = useState<OnCallScheduleRequest["rotation"]>(schedule?.rotation ?? "weekly");
  const [day, setDay] = useState(schedule?.handoff_day ?? 1);
  const [time, setTime] = useState(schedule?.handoff_time ?? "09:00");
  const [zone, setZone] = useState(schedule?.time_zone ?? browserTimeZone());
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const peopleFetcher = useCallback(
    (signal: AbortSignal): Promise<{ people: OnCallPerson[] }> =>
      chosen ? api.onCallPeople({ customer_id: chosen.customer_id, site_id: chosen.site_id }, signal) : Promise.resolve({ people: [] }),
    // Only a change of place asks again.
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [chosen?.value],
  );
  const { data: candidates } = usePolledData(peopleFetcher);
  const addable = (candidates?.people ?? []).filter((p) => !members.some((m) => m.id === p.id));

  async function submit(event: FormEvent) {
    event.preventDefault();
    if (!chosen) return setError(t("onCall.form.missingPlace"));
    setBusy(true);
    setError(null);
    const body: OnCallScheduleRequest = {
      name: name.trim() || chosen.place,
      customer_id: chosen.customer_id,
      site_id: chosen.site_id,
      time_zone: zone,
      rotation,
      handoff_time: time,
      handoff_day: rotation === "weekly" ? day : null,
      members: members.map((m) => m.id),
      people_per_turn: Math.min(perTurn, Math.max(members.length, 1)),
      follow_up_only: followUpOnly,
    };
    try {
      if (schedule) await api.updateOnCallSchedule(schedule.id, body);
      else await api.createOnCallSchedule(body);
      onSaved();
    } catch (e) {
      setError(describeError(e));
      setBusy(false);
    }
  }

  const missing = (candidates?.people ?? []).filter((p) => members.some((m) => m.id === p.id) && !p.has_contact);
  return (
    <form className={styles.form} onSubmit={(e) => void submit(e)} aria-label={schedule ? t("onCall.form.edit", { name: schedule.name }) : t("onCall.form.new")}>
      <div className={admin.formGrid}>
        <label className={admin.field}>
          {t("onCall.form.name")}
          <input
            className={fieldClass}
            maxLength={80}
            value={name}
            placeholder={chosen ? chosen.place : t("onCall.form.namePlaceholder")}
            onChange={(e) => setName(e.target.value)}
          />
        </label>
        {scopes.length > 1 && (
          <label className={admin.field}>
            {t("onCall.form.for")}
            <select className={fieldClass} required value={chosen?.value ?? ""} onChange={(e) => setScope(e.target.value)}>
              <option value="" disabled>
                {t("onCall.choose")}
              </option>
              {scopes.map((s) => (
                <option key={s.value} value={s.value}>
                  {s.label}
                </option>
              ))}
            </select>
            {chosen && <span className={admin.fieldNote}>{t("onCall.form.forNote", { place: chosen.place })}</span>}
          </label>
        )}
      </div>
      <label className={admin.field}>
        {t("onCall.form.told")}
        <select className={fieldClass} value={followUpOnly ? "follow_up" : "first"} onChange={(e) => setFollowUpOnly(e.target.value === "follow_up")}>
          <option value="first">{t("onCall.form.toldFirst")}</option>
          <option value="follow_up">{t("onCall.form.toldFollowUp")}</option>
        </select>
        <span className={admin.fieldNote}>{followUpOnly ? t("onCall.form.toldFollowUpNote") : t("onCall.form.toldFirstNote")}</span>
      </label>
      <fieldset className={styles.people}>
        <legend>{t("onCall.form.people")}</legend>
        <ol className={styles.order}>
          {members.map((m, i) => (
            <li key={m.id}>
              <span>{m.username}</span>
              <Button size="small" disabled={i === 0} aria-label={t("onCall.form.up", { name: m.username })} onClick={() => setMembers(move(members, i, -1))}>
                ↑
              </Button>
              <Button size="small" disabled={i === members.length - 1} aria-label={t("onCall.form.down", { name: m.username })} onClick={() => setMembers(move(members, i, 1))}>
                ↓
              </Button>
              <Button size="small" aria-label={t("onCall.form.takeOff", { name: m.username })} onClick={() => setMembers(members.filter((x) => x.id !== m.id))}>
                {t("onCall.remove")}
              </Button>
            </li>
          ))}
        </ol>
        {chosen && (
          <label className={admin.field}>
            {t("onCall.form.add")}
            <select
              className={fieldClass}
              value=""
              onChange={(e) => {
                const person = addable.find((p) => p.id === e.target.value);
                if (person) setMembers([...members, { id: person.id, username: person.username }]);
              }}
            >
              <option value="">{addable.length ? t("onCall.choose") : t("onCall.form.nobodyElse")}</option>
              {addable.map((p) => (
                <option key={p.id} value={p.id}>
                  {p.has_contact ? p.username : t("onCall.noContactYet", { name: p.username })}
                </option>
              ))}
            </select>
          </label>
        )}
        {members.length > 1 && (
          <label className={admin.field}>
            {t("onCall.form.atOnce")}
            <select className={fieldClass} value={Math.min(perTurn, members.length)} onChange={(e) => setPerTurn(Number(e.target.value))}>
              {Array.from({ length: Math.min(5, members.length) }, (_, i) => i + 1).map((n) => (
                <option key={n} value={n}>
                  {n}
                </option>
              ))}
            </select>
            <span className={admin.fieldNote}>
              {Math.min(perTurn, members.length) > 1
                ? t("onCall.form.atOnceExample", {
                    count: Math.min(perTurn, members.length),
                    first: names(members.slice(0, Math.min(perTurn, members.length)).map((m) => m.username)),
                  })
                : t("onCall.form.atOnceNote")}
            </span>
          </label>
        )}
        {missing.length > 0 && (
          <p className={admin.fieldNote}>
            {t("onCall.form.missingContact", { count: missing.length, names: missing.map((m) => m.username).join(", ") })}
          </p>
        )}
      </fieldset>
      <div className={admin.formGrid}>
        <label className={admin.field}>
          {t("onCall.form.handoff")}
          <select className={fieldClass} value={rotation} onChange={(e) => setRotation(e.target.value as typeof rotation)}>
            <option value="weekly">{t("onCall.form.weekly")}</option>
            <option value="daily">{t("onCall.form.daily")}</option>
          </select>
        </label>
        {rotation === "weekly" && (
          <label className={admin.field}>
            {t("onCall.form.on")}
            <select className={fieldClass} value={day} onChange={(e) => setDay(Number(e.target.value))}>
              {WEEKDAYS.map((weekday) => (
                <option key={weekday} value={weekday}>
                  {weekdayName(weekday)}
                </option>
              ))}
            </select>
          </label>
        )}
        <label className={admin.field}>
          {t("onCall.form.at")}
          <input className={fieldClass} type="time" required value={time} onChange={(e) => setTime(e.target.value)} />
        </label>
        <label className={admin.field}>
          {t("onCall.form.zone")}
          <select className={fieldClass} value={zone} onChange={(e) => setZone(e.target.value)}>
            {timeZones(zone).map((z) => (
              <option key={z} value={z}>
                {z.replaceAll("_", " ")}
              </option>
            ))}
          </select>
          <span className={admin.fieldNote}>{t("onCall.form.zoneNote")}</span>
        </label>
      </div>
      <p className={admin.fieldNote}>
        {schedule ? t("onCall.form.staysOn") : t("onCall.form.firstNow")}
      </p>
      <div className={admin.formFoot}>
        <Button type="submit" variant="k" disabled={busy || members.length === 0}>
          {busy ? t("onCall.saving") : schedule ? t("onCall.save") : t("onCall.form.create")}
        </Button>
        <Button onClick={onCancel} disabled={busy}>
          {t("onCall.cancel")}
        </Button>
        {error && (
          <p className={admin.formError} role="alert">
            {error}
          </p>
        )}
      </div>
    </form>
  );
}

/** One schedule: now and next, gaps ahead, the next two weeks, the turns, covers. */
function ScheduleCard({
  schedule,
  several,
  followUps,
  onChanged,
}: {
  schedule: OnCallSchedule;
  several: boolean;
  /** Follow-ups the user administers; absent for others. */
  followUps?: FollowUpPolicyList;
  onChanged: () => void;
}) {
  const [covering, setCovering] = useState<OnCallTurn | null | undefined>(undefined);
  const [editing, setEditing] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const titleId = useId();
  const place = placeName(schedule, several, useMultiCustomer());
  const now = onCallNow(schedule);
  const next = onCallNext(schedule);
  const ahead = gaps(schedule);
  const isNow = (turn: OnCallTurn) => now.some((n) => n.seat === turn.seat && n.starts_at === turn.starts_at);
  const together = (turns: OnCallTurn[]) => names(turns.map(who));
  const why = (turn: OnCallTurn) => (turn.problem ? problemText(turn.problem, turn.username, place) : "");
  const fallback = schedule.fallback.length
    ? t("onCall.fallback.told", { count: schedule.fallback.length, names: schedule.fallback.join(", ") })
    : schedule.can_manage
      ? t("onCall.fallback.channels")
      : t("onCall.fallback.administrators");

  async function removeOverride(id: string) {
    setError(null);
    try {
      await api.deleteOnCallOverride(id);
      onChanged();
    } catch (e) {
      setError(describeError(e));
    }
  }

  if (editing) {
    return (
      <section className={styles.card} aria-label={schedule.name}>
        <ScheduleForm
          schedule={schedule}
          onCancel={() => setEditing(false)}
          onSaved={() => {
            setEditing(false);
            onChanged();
          }}
        />
      </section>
    );
  }
  return (
    <section className={styles.card} aria-labelledby={titleId}>
      <div>
        <h2 id={titleId} className={styles.cardTitle}>
          {schedule.name}
        </h2>
        <p className={styles.help}>
          {place} · {handoffRule(schedule)}
          {schedule.people_per_turn > 1 && ` · ${t("onCall.card.atOnce", { count: schedule.people_per_turn })}`}
          {schedule.follow_up_only && ` · ${t("onCall.card.followUpOnly")}`}
        </p>
      </div>
      <div className={styles.nowNext}>
        <div>
          <span className={styles.label}>{t("onCall.card.now")}</span>
          <strong className={now.some((n) => n.problem) ? styles.bad : undefined}>
            {now.length ? together(now) : t("onCall.nobodyStart")}
          </strong>
          {now[0] && <span className={admin.dim}>{t("onCall.card.until", { when: formatWhen(new Date(now[0].ends_at)) })}</span>}
        </div>
        {next[0] && (
          <div>
            <span className={styles.label}>{t("onCall.card.next")}</span>
            <strong className={next.some((n) => n.problem) ? styles.bad : undefined}>{together(next)}</strong>
            <span className={admin.dim}>{t("onCall.card.from", { when: formatWhen(new Date(next[0].starts_at)) })}</span>
          </div>
        )}
      </div>
      {schedule.follow_up_only && <SecondLevel schedule={schedule} place={place} followUps={followUps} onChanged={onChanged} />}
      {ahead.map((gap) => (
        <Banner key={`${gap.seat}-${gap.starts_at}`} tone={isNow(gap) ? "bad" : "warn"}>
          <strong>
            {isNow(gap)
              ? t("onCall.gap.now")
              : t("onCall.gap.period", { from: formatWhen(new Date(gap.starts_at)), until: formatWhen(new Date(gap.ends_at)) })}
          </strong>{" "}
          {t("onCall.gap.during", { why: why(gap), fallback })}
        </Banner>
      ))}
      {schedule.can_manage && !schedule.mail_host && schedule.members.some((m) => m.problem === "no_mail_server") && (
        <Banner tone="info">{t("onCall.card.mailHost")}</Banner>
      )}
      <TurnStrip label={t("onCall.timeline.label", { name: schedule.name })} lanes={scheduleLanes(schedule)} now={new Date()} />
      {covering !== undefined && (
        <CoverForm
          schedule={schedule}
          turn={covering}
          onCancel={() => setCovering(undefined)}
          onDone={() => {
            setCovering(undefined);
            onChanged();
          }}
        />
      )}
      <ul className={styles.turns} aria-label={t("onCall.turns.label", { name: schedule.name })}>
        {schedule.turns.map((turn) => (
          <li key={`${turn.seat}-${turn.starts_at}`} className={styles.turn}>
            <span className={styles.turnWhen}>
              {t("onCall.turns.when", {
                from: isNow(turn) ? t("onCall.now") : formatWhen(new Date(turn.starts_at)),
                until: formatWhen(new Date(turn.ends_at)),
              })}
            </span>
            <span className={styles.turnWho}>{who(turn)}</span>
            <span className={styles.turnNote}>
              {turn.problem ? (
                <Label tone="warn">{t("onCall.gap", { why: why(turn) })}</Label>
              ) : turn.override_id ? (
                <Label tone="info">{t("onCall.covering")}</Label>
              ) : null}
            </span>
            {schedule.can_manage && (
              <Button
                size="small"
                aria-label={t("onCall.cover.someoneFor", { who: who(turn), when: formatWhen(new Date(turn.starts_at)) })}
                onClick={() => setCovering(turn)}
              >
                {t("onCall.cover.button")}
              </Button>
            )}
          </li>
        ))}
      </ul>
      {schedule.overrides.length > 0 && (
        <ul className={styles.overrides} aria-label={t("onCall.covering")}>
          {schedule.overrides.map((o) => (
            <li key={o.id}>
              {t("onCall.cover.line", {
                name: o.username ?? t("onCall.removedUserStart"),
                from: formatWhen(new Date(o.starts_at)),
                until: formatWhen(new Date(o.ends_at)),
              })}{" "}
              {schedule.can_manage && (
                <Button
                  size="small"
                  aria-label={
                    o.username
                      ? t("onCall.cover.remove", { name: o.username, when: formatWhen(new Date(o.starts_at)) })
                      : t("onCall.cover.removeUnnamed", { when: formatWhen(new Date(o.starts_at)) })
                  }
                  onClick={() => void removeOverride(o.id)}
                >
                  {t("onCall.remove")}
                </Button>
              )}
            </li>
          ))}
        </ul>
      )}
      {error && <p role="alert">{error}</p>}
      {schedule.can_manage && (
        <div className={styles.buttons}>
          <Button onClick={() => setCovering(null)}>{t("onCall.cover.someone")}</Button>
          <Button onClick={() => setEditing(true)}>{t("onCall.edit")}</Button>
          <InlineConfirm
            trigger={t("onCall.delete.trigger")}
            title={t("onCall.delete.title", { name: schedule.name })}
            consequence={t("onCall.delete.consequence")}
            confirmLabel={t("onCall.delete.confirm", { name: schedule.name })}
            onConfirm={async () => {
              await api.deleteOnCallSchedule(schedule.id);
              onChanged();
            }}
            describeError={describeError}
          />
        </div>
      )}
    </section>
  );
}

/** The default wait of a step added from a schedule, as the default follow-up's. */
const SECOND_LEVEL_MINUTES = 15;

/**
 * A schedule for follow-ups only (ADR-0171): which steps tell it, or, when
 * none does, that its people are never told, with a button to add a step.
 */
function SecondLevel({
  schedule,
  place,
  followUps,
  onChanged,
}: {
  schedule: OnCallSchedule;
  place: string;
  followUps?: FollowUpPolicyList;
  onChanged: () => void;
}) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  if (!followUps) return <p className={admin.fieldNote}>{t("onCall.second.only")}</p>;
  const naming = stepsNaming(schedule, followUps.policies);

  async function addStep() {
    if (!followUps) return;
    setBusy(true);
    setError(null);
    const own = placePolicy(schedule, followUps.policies);
    const step = { after_minutes: SECOND_LEVEL_MINUTES, on_call: [schedule.id], users: [], channels: [], administrators: false };
    // Without a follow-up of its own, the place had the default: keep it after the new step.
    const steps = own ? [...own.steps.map(stepRequest), step] : [step, ...followUps.default_steps.map(stepRequest)];
    try {
      await api.saveFollowUpPolicy({
        customer_id: schedule.site_id ? null : schedule.customer_id,
        site_id: schedule.site_id,
        steps,
      });
      onChanged();
    } catch (e) {
      setError(describeError(e));
    } finally {
      setBusy(false);
    }
  }

  if (naming.length > 0) {
    return (
      <ul className={styles.overrides} aria-label={t("onCall.second.label")}>
        {naming.map((n) => (
          <li key={`${n.policy.id}-${n.step}`}>
            {t("onCall.second.told", {
              minutes: minutesText(n.minutes),
              step: n.step,
              place: n.policy.site_name ?? n.policy.customer_name ?? t("onCall.second.everything"),
            })}
          </li>
        ))}
      </ul>
    );
  }
  return (
    <Banner tone="warn">
      <strong>{t("onCall.second.neverTitle")}</strong> {t("onCall.second.never", { place })}{" "}
      <Button size="small" disabled={busy} onClick={() => void addStep()}>
        {t("onCall.second.add", { minutes: minutesText(SECOND_LEVEL_MINUTES) })}
      </Button>
      {error && <span role="alert"> {error}</span>}
    </Banner>
  );
}

const load = (signal: AbortSignal) => api.onCallSchedules(signal);
const loadContact = (signal: AbortSignal) => api.contact(signal);
const loadFollowUps = (signal: AbortSignal) => api.followUpPolicies(signal);

/** Where the "Create a schedule" button of the banner leads. */
const PLANNING_ID = "planning";

/**
 * "On call now": who is told in person of a new alert, from the schedules
 * told first. Red when nobody is, with what happens instead.
 */
function NowBanner({
  schedules,
  canCreate,
  wait,
}: {
  schedules: OnCallSchedule[];
  canCreate: boolean;
  /** Minutes before the default follow-up tells the administrators; unknown to others. */
  wait: number | null;
}) {
  const titleId = useId();
  const first = schedules.filter((s) => !s.follow_up_only);
  const turns = first.flatMap(onCallNow);
  const reached = turns.filter((turn) => !turn.problem);
  const people = [...new Set(reached.map(who))];
  const tone = people.length === 0 ? "bad" : reached.length < turns.length ? "warn" : "ok";
  const until = reached.reduce<number | null>((end, turn) => Math.min(end ?? Infinity, Date.parse(turn.ends_at)), null);
  return (
    <section className={cx(styles.now, styles[`now-${tone}`])} aria-labelledby={titleId}>
      <span className={styles.avatar} aria-hidden="true">
        <svg width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round">
          <circle cx="12" cy="8" r="4" />
          <path d={people.length === 0 ? "M4 21c0-4 4-6 8-6s8 2 8 6M3 3l18 18" : "M4 21c0-4 4-6 8-6s8 2 8 6"} />
        </svg>
      </span>
      <div className={styles.nowText}>
        <h2 id={titleId} className={styles.nowLabel}>
          {t("onCall.card.now")}
        </h2>
        <p className={styles.nowWho}>{people.length ? names(people) : t("onCall.nobodyStart")}</p>
        <p className={styles.nowLine}>
          {people.length > 0
            ? until !== null && t("onCall.now.until", { when: formatWhen(new Date(until)) })
            : first.length > 0
              ? t("onCall.now.gap")
              : `${t("onCall.now.noSchedule")}${wait !== null ? ` ${t("onCall.now.followUp", { minutes: minutesText(wait) })}` : ""}`}
        </p>
      </div>
      {first.length === 0 && canCreate && (
        <a href={`#${PLANNING_ID}`} className={buttonClass({ variant: "danger" })}>
          {t("onCall.now.create")}
        </a>
      )}
    </section>
  );
}

/** Done (green), still to do (red). */
type StepState = "done" | "todo";

interface SetupStep {
  key: string;
  state: StepState;
  title: ReactNode;
  description?: ReactNode;
  tag?: ReactNode;
}

/** Numbered tiles of what on call needs, three abreast, one under the other on a phone. */
function SetupSteps({ label, steps }: { label: string; steps: readonly SetupStep[] }) {
  return (
    <ol className={styles.setup} aria-label={label}>
      {steps.map((step, i) => (
        <li key={step.key} className={styles.setupStep}>
          <span className={cx(styles.setupNumber, styles[step.state])} aria-hidden="true">
            {i + 1}
          </span>
          <div className={styles.setupText}>
            <strong className={styles.setupTitle}>
              <span className="visually-hidden">{step.state === "done" ? t("onCall.setup.done") : t("onCall.setup.todo")}: </span>
              {step.title}
            </strong>
            {step.description !== undefined && <span className={styles.help}>{step.description}</span>}
            <span className={cx(styles.tag, styles[step.state])} aria-hidden="true">
              {step.tag ?? (step.state === "done" ? t("onCall.setup.done") : t("onCall.setup.todo"))}
            </span>
          </div>
        </li>
      ))}
    </ol>
  );
}

/**
 * No schedule yet: what a weekly rotation of the people of the widest
 * place the user administers would look like, made in one click, or the
 * form to choose otherwise.
 */
function RotationPreview({ onCustomize, onCreated }: { onCustomize: () => void; onCreated: () => void }) {
  const me = useMe();
  const { data: places } = usePolledData(loadPlaces);
  const place = channelScopes(me, places?.customers ?? [], places?.sites ?? [])[0];
  const fetcher = useCallback(
    (signal: AbortSignal): Promise<{ people: OnCallPerson[] }> =>
      place ? api.onCallPeople({ customer_id: place.customer_id, site_id: place.site_id }, signal) : Promise.resolve({ people: [] }),
    // Only a change of place asks again.
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [place?.value],
  );
  const { data } = usePolledData(fetcher);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const people = data?.people ?? [];
  const zone = browserTimeZone();
  const rule = { rotation: "weekly" as const, handoff_day: 1, handoff_time: "09:00", time_zone: zone };
  const now = new Date();
  // The first person from now to the next Monday 09:00, then one week each.
  const monday = weekStart(now);
  monday.setHours(9);
  if (monday.getTime() <= now.getTime()) monday.setDate(monday.getDate() + 7);
  const bars: Bar[] = people.length
    ? Array.from({ length: 3 }, (_, k) => ({
        key: String(k),
        who: people[k % people.length]!.username,
        start: k === 0 ? now.getTime() : monday.getTime() + (k - 1) * 7 * DAY_MS,
        end: monday.getTime() + k * 7 * DAY_MS,
        person: k % people.length,
      }))
    : [];

  async function create() {
    if (!place) return;
    setBusy(true);
    setError(null);
    try {
      await api.createOnCallSchedule({
        name: place.label,
        customer_id: place.customer_id,
        site_id: place.site_id,
        ...rule,
        members: people.map((p) => p.id),
        people_per_turn: 1,
        follow_up_only: false,
      });
      onCreated();
    } catch (e) {
      setError(describeError(e));
      setBusy(false);
    }
  }

  return (
    <section className={styles.card} id={PLANNING_ID} aria-labelledby="planning-title">
      <div className={styles.cardHead}>
        <div>
          <h2 id="planning-title" className={styles.cardTitle}>
            {t("onCall.schedule.title")}
          </h2>
          <p className={styles.help}>{people.length ? t("onCall.preview.text", { count: people.length }) : t("onCall.empty.admin")}</p>
        </div>
        {people.length > 0 && <span className={cx(styles.tag, styles.info)}>{t("onCall.preview.tag")}</span>}
      </div>
      {people.length > 0 && <TurnStrip label={t("onCall.preview.tag")} lanes={[bars]} now={now} preview />}
      {people.length > 0 && (
        <div className={styles.buttons}>
          <Button variant="k" disabled={busy} onClick={() => void create()}>
            {busy ? t("onCall.saving") : t("onCall.preview.create")}
          </Button>
          <Button disabled={busy} onClick={onCustomize}>
            {t("onCall.preview.customize")}
          </Button>
          <span className={styles.help}>
            {handoffRule(rule)} · {t("onCall.preview.covers")}
          </span>
        </div>
      )}
      {error && (
        <p className={admin.formError} role="alert">
          {error}
        </p>
      )}
    </section>
  );
}

/** `/on-call/`: who is on call now, what is left to set up, how the user is reached, the schedules and the follow-up. */
export function OnCallPage() {
  const me = useMe();
  const scope = useScope();
  const { data, error, stale, failures, updatedAt, refresh } = usePolledData(load);
  const contact = usePolledData(loadContact);
  const [adding, setAdding] = useState(false);
  const schedules = (data?.schedules ?? []).filter(
    (s) =>
      (!scope.customerId || !s.customer_id || s.customer_id === scope.customerId) &&
      (!scope.siteId || !s.site_id || s.site_id === scope.siteId),
  );
  const several = multiCustomer(me) && new Set((data?.schedules ?? []).map((s) => s.customer_id).filter(Boolean)).size > 1;
  const canCreate = isAdministrator(me);
  const followUps = usePolledData(loadFollowUps, { enabled: canCreate });
  // Remounted after a step is added here, so the follow-up section shows it at once.
  const [followUpVersion, setFollowUpVersion] = useState(0);
  const changed = () => {
    refresh();
    followUps.refresh();
    setFollowUpVersion((v) => v + 1);
  };
  // The schedules say who cannot be told, so they follow a contact saved here.
  const contactSaved = () => {
    contact.refresh();
    refresh();
  };
  const wait = followUps.data ? administratorsWait(followUps.data.default_steps) : null;
  const reached = contact.data ? Boolean(contact.data.email || contact.data.kind) : true;
  const steps: SetupStep[] = contact.data
    ? [
        {
          key: "contact",
          state: reached ? "done" : "todo",
          title: t("onCall.contact.title"),
          description: reached ? t("onCall.contact.by", { how: described(contact.data) }) : t("onCall.setup.contactTodo"),
        },
        {
          key: "schedule",
          state: schedules.length ? "done" : "todo",
          title: t("onCall.setup.schedule"),
          description: schedules.length ? t("onCall.setup.scheduleDone", { count: schedules.length }) : t("onCall.setup.scheduleTodo"),
        },
        ...(followUps.data
          ? [
              {
                key: "follow-up",
                state: "done" as const,
                title: t("onCall.setup.followUp"),
                description: followUps.data.policies.length
                  ? t("onCall.setup.followUpSet", { count: followUps.data.policies.length })
                  : t("onCall.setup.followUpDefault"),
                tag: followUps.data.policies.length ? undefined : t("onCall.setup.default"),
              },
            ]
          : []),
      ]
    : [];
  return (
    <Page>
      <PageHeader
        title={t("onCall.title")}
        meta={<RefreshLine updatedAt={updatedAt} stale={stale} />}
        actions={
          canCreate && (
            <Button variant="k" aria-expanded={adding} onClick={() => setAdding(!adding)}>
              <span aria-hidden="true">+ </span>
              {t("onCall.form.new")}
            </Button>
          )
        }
        sub={<p className={styles.lead}>{t("onCall.lead")}</p>}
      />
      {stale && updatedAt && <StaleBanner error={describeError(error)} updatedAt={updatedAt} failures={failures} onRetry={refresh} />}
      {data && <NowBanner schedules={schedules} canCreate={canCreate} wait={wait} />}
      {data && steps.some((s) => s.state === "todo") && (
        <section className={styles.card} aria-labelledby="setup-title">
          <h2 id="setup-title" className={styles.cardTitle}>
            {t("onCall.setup.title")}
          </h2>
          <SetupSteps label={t("onCall.setup.label")} steps={steps} />
        </section>
      )}
      <ContactSection contact={contact.data ?? null} error={contact.error} onSaved={contactSaved} />
      {adding && (
        <section className={styles.card} aria-label={t("onCall.form.new")}>
          <ScheduleForm
            onCancel={() => setAdding(false)}
            onSaved={() => {
              setAdding(false);
              refresh();
            }}
          />
        </section>
      )}
      {!data && error !== null && !isUnauthorized(error) ? (
        <ErrorState what={t("onCall.what")} error={describeError(error)} onRetry={refresh} />
      ) : data && schedules.length === 0 ? (
        !adding &&
        (canCreate ? (
          <RotationPreview onCustomize={() => setAdding(true)} onCreated={refresh} />
        ) : (
          <section className={styles.card} id={PLANNING_ID} aria-labelledby="planning-title">
            <h2 id="planning-title" className={styles.cardTitle}>
              {t("onCall.schedule.title")}
            </h2>
            <p className={styles.help}>{t("onCall.empty.other")}</p>
          </section>
        ))
      ) : (
        schedules.map((s) => <ScheduleCard key={s.id} schedule={s} several={several} followUps={followUps.data ?? undefined} onChanged={changed} />)
      )}
      <FollowUpSection key={followUpVersion} enabled={canCreate} />
    </Page>
  );
}
