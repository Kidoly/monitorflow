"use client";

import { useEffect, useId, useMemo, useRef, useState } from "react";

import { t } from "@/i18n";
import type { PanelServers, Server, Within } from "@/lib/api";
import { MAX_NAMED_SERVERS, placesOf } from "@/lib/dashboards";
import { Button, fieldClass } from "@/components/ui/Button";
import { SearchField } from "@/components/ui/SearchField";
import { type Segment, SegmentedControl } from "@/components/ui/SegmentedControl";

import admin from "../AdminPages.module.css";
import own from "./ServerPicker.module.css";
import { type ServersChoice, type ServersProblem, addMatches, matchServers, serverChoices, serversMessage, serversProblem, tagsOf } from "./servers";

/** Servers listed at once in "Chosen"; the search narrows the rest. */
const SHOWN_SERVERS = 100;

const ORDER: readonly ServersChoice[] = ["all", "site", "customer", "tag", "list"];

const KIND_LABEL = {
  all: "dashboards.form.every",
  site: "dashboards.form.oneSite",
  customer: "dashboards.form.oneCustomer",
  tag: "dashboards.form.tagged",
  list: "dashboards.form.chosen",
} as const;

/**
 * Which servers a panel shows (ADR-0219): every server, one site, one
 * customer or chosen ones. Chosen servers are found by name, all the
 * results at once up to the limit, and shown as chips that each remove one;
 * the checkbox list stays for browsing. Errors sit by the list.
 */
export function ServerPicker({
  value,
  onChange,
  servers,
  within,
  multiCustomer,
  tries,
}: {
  value: PanelServers;
  onChange: (servers: PanelServers) => void;
  /** The servers the dashboard may name. */
  servers: Server[];
  within: Within;
  multiCustomer: boolean;
  /** Times the form was sent with servers it cannot take: the error shows and the search takes focus after each. */
  tries: number;
}) {
  const id = useId();
  const [search, setSearch] = useState("");
  /** Matches the last "choose the results" left out at the limit. */
  const [leftOut, setLeftOut] = useState(0);
  const searchRef = useRef<HTMLInputElement>(null);
  const chipButtons = useRef(new Map<string, HTMLButtonElement>());
  /** Where focus goes once a removed chip is gone: another chip, or the search when none is left. */
  const focusNext = useRef<string | null | undefined>(undefined);

  const places = useMemo(() => placesOf(servers), [servers]);
  const tags = useMemo(() => tagsOf(servers), [servers]);
  const byId = useMemo(() => new Map(servers.map((s) => [s.id, s])), [servers]);
  const choices = serverChoices(servers, within, multiCustomer);
  // A stored kind no longer offered (one site left) still shows as chosen.
  const options: Segment<ServersChoice>[] = ORDER.filter((k) => choices.includes(k) || k === value.kind).map((k) => ({
    value: k,
    label: t(KIND_LABEL[k]),
  }));

  const chosen = value.kind === "list" ? value.ids : [];
  const matches = matchServers(servers, search);
  const full = chosen.length >= MAX_NAMED_SERVERS;
  const addable = matches.some((s) => !chosen.includes(s.id));
  const severalSites = places.sites.length > 1;

  const problem = serversProblem(value);
  // Nothing chosen yet is no error until the form is sent; too many always is.
  const shownProblem: ServersProblem | null = problem === "tooMany" || (problem && tries > 0) ? problem : null;
  const error = shownProblem ? serversMessage(shownProblem, choices) : null;
  const wider = choices.includes("customer") ? t("dashboards.form.widerPlaces") : choices.includes("site") ? t("dashboards.form.widerSite") : "";
  const limit =
    leftOut > 0
      ? t("dashboards.form.limitLeftOut", { count: leftOut, max: MAX_NAMED_SERVERS })
      : full && !error
        ? t("dashboards.form.limitReached", { max: MAX_NAMED_SERVERS })
        : "";

  const countId = `${id}-count`;
  const errorId = `${id}-error`;
  const describedBy = error ? `${countId} ${errorId}` : countId;

  const handledTries = useRef(tries);
  useEffect(() => {
    if (tries === handledTries.current) return;
    handledTries.current = tries;
    if (error) searchRef.current?.focus();
  }, [tries, error]);

  useEffect(() => {
    if (focusNext.current === undefined) return;
    const next = focusNext.current;
    focusNext.current = undefined;
    (next === null ? searchRef.current : chipButtons.current.get(next))?.focus();
  });

  function setKind(kind: ServersChoice) {
    setLeftOut(0);
    if (kind === "all") return onChange({ kind });
    if (kind === "list") return onChange({ kind, ids: chosen });
    const first = kind === "site" ? places.sites[0]?.id : kind === "tag" ? tags[0]?.id : places.customers[0]?.id;
    onChange({ kind, id: first ?? "" });
  }

  function setIds(ids: string[]) {
    setLeftOut(0);
    onChange({ kind: "list", ids });
  }

  function chooseResults() {
    const added = addMatches(chosen, matches);
    onChange({ kind: "list", ids: added.ids });
    setLeftOut(added.leftOut);
  }

  function remove(index: number) {
    focusNext.current = chosen[index + 1] ?? chosen[index - 1] ?? null;
    setIds(chosen.filter((_, i) => i !== index));
  }

  return (
    <fieldset className={own.picker}>
      <legend className={admin.legend} id={`${id}-legend`}>
        {t("dashboards.form.servers")}
      </legend>
      <SegmentedControl labelledBy={`${id}-legend`} options={options} value={value.kind} onChange={setKind} />

      {value.kind === "site" && (
        <label className={`${admin.field} ${own.place}`}>
          {t("dashboards.form.site")}
          <select className={fieldClass} value={value.id} onChange={(e) => onChange({ kind: "site", id: e.target.value })}>
            {places.sites.map((s) => (
              <option key={s.id} value={s.id}>
                {s.name}
              </option>
            ))}
          </select>
        </label>
      )}
      {value.kind === "tag" && (
        <label className={`${admin.field} ${own.place}`}>
          {t("dashboards.form.tag")}
          <select className={fieldClass} value={value.id} onChange={(e) => onChange({ kind: "tag", id: e.target.value })}>
            {!tags.some((g) => g.id === value.id) && <option value={value.id}>{t("tags.select.gone")}</option>}
            {tags.map((g) => (
              <option key={g.id} value={g.id}>
                {g.name}
              </option>
            ))}
          </select>
          <span className={admin.fieldNote}>{t("dashboards.form.tagNote")}</span>
        </label>
      )}
      {value.kind === "customer" && (
        <label className={`${admin.field} ${own.place}`}>
          {t("dashboards.form.customer")}
          <select className={fieldClass} value={value.id} onChange={(e) => onChange({ kind: "customer", id: e.target.value })}>
            {places.customers.map((c) => (
              <option key={c.id} value={c.id}>
                {c.name}
              </option>
            ))}
          </select>
        </label>
      )}

      {value.kind === "list" && (
        <>
          <div className={own.findRow}>
            <SearchField
              ref={searchRef}
              boxClassName={own.search}
              label={t("dashboards.form.find")}
              placeholder={t("dashboards.form.find")}
              value={search}
              aria-describedby={describedBy}
              onChange={(e) => {
                setSearch(e.target.value);
                setLeftOut(0);
              }}
            />
            {matches.length > 0 && (
              <Button disabled={full || !addable} aria-describedby={countId} onClick={chooseResults}>
                {t("dashboards.form.chooseResults", { count: matches.length })}
              </Button>
            )}
          </div>

          {chosen.length > 0 && (
            <ul className={own.chips} aria-label={t("dashboards.form.chosen")}>
              {chosen.map((serverId, index) => {
                const name = byId.get(serverId)?.hostname ?? serverId;
                return (
                  <li key={serverId}>
                    {name}
                    <button
                      type="button"
                      ref={(button) => {
                        if (button) chipButtons.current.set(serverId, button);
                        else chipButtons.current.delete(serverId);
                      }}
                      aria-label={t("dashboards.form.removeServer", { name })}
                      onClick={() => remove(index)}
                    >
                      <span aria-hidden="true">×</span>
                    </button>
                  </li>
                );
              })}
            </ul>
          )}

          <p className={own.count} id={countId}>
            {t("dashboards.form.chosenCount", { count: chosen.length, max: MAX_NAMED_SERVERS })}
            <span className={own.limit} role="status">
              {limit && [limit, wider].filter(Boolean).join(" ")}
            </span>
          </p>
          {error && (
            <p className={own.error} id={errorId} role="alert">
              {error}
            </p>
          )}

          <div className={own.list} role="group" aria-label={t("dashboards.form.serverList")} aria-describedby={describedBy}>
            {matches.slice(0, SHOWN_SERVERS).map((s) => {
              const checked = chosen.includes(s.id);
              return (
                <label key={s.id}>
                  <input
                    type="checkbox"
                    checked={checked}
                    disabled={!checked && full}
                    onChange={(e) => setIds(e.target.checked ? [...chosen, s.id] : chosen.filter((x) => x !== s.id))}
                  />
                  {s.hostname}
                  {severalSites && (
                    <>
                      {" "}
                      <span className={own.site}>{s.site_name}</span>
                    </>
                  )}
                </label>
              );
            })}
            {matches.length > SHOWN_SERVERS && (
              <span className={admin.fieldNote}>{t("dashboards.form.more", { count: matches.length - SHOWN_SERVERS })}</span>
            )}
            {matches.length === 0 && <span className={admin.fieldNote}>{t("dashboards.form.noMatch")}</span>}
          </div>
        </>
      )}
    </fieldset>
  );
}

/** In the preview's place while the chosen servers cannot make a panel. */
export function ServersPreviewNote({ problem }: { problem: ServersProblem }) {
  return (
    <p className={own.previewNote}>
      {problem === "none" ? t("dashboards.form.chooseToPreview") : t("dashboards.form.fewerToPreview", { max: MAX_NAMED_SERVERS })}
    </p>
  );
}
