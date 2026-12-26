"use client";

import Link from "next/link";
import { type FormEvent, useCallback, useState } from "react";

import { t } from "@/i18n";
import {
  type AssignedRepository,
  type Repository,
  type RepositoryStatus,
  type ServerDetail,
  type ServerRepositories as ServerData,
  type Site,
  type SiteRepositories as SiteData,
  api,
  describeError,
} from "@/lib/api";
import { administersCustomer, useMe } from "@/lib/me";
import { NEW_REPOSITORY_PATH, serverHref } from "@/lib/routes";
import { usePolledData } from "@/lib/usePolledData";

import { LoadState } from "./LoadState";
import styles from "./PackageSources.module.css";
import { Button, ButtonLink, fieldClass } from "./ui/Button";
import { type Column, DataTable } from "./ui/DataTable";
import { Field, FormActions } from "./ui/Form";
import { InlineConfirm } from "./ui/InlineConfirm";
import { Banner } from "./ui/PageState";
import { Label } from "./ui/StatusLabel";
import { TableBox } from "./ui/TableBox";
import type { Tone } from "./ui/tone";

/** The word for `status` and its tint. */
function word(status: RepositoryStatus): [string, Tone] {
  switch (status.state) {
    case "applied":
      return [t("repositoriesOn.state.applied"), "ok"];
    case "failed":
      return [t("repositoriesOn.state.failed"), "bad"];
    case "impossible":
      return [t("repositoriesOn.state.impossible"), "neutral"];
    case "pending":
      return status.code === "sending" ? [t("repositoriesOn.state.pending"), "info"] : [t("repositoriesOn.state.waiting"), "warn"];
  }
}

/** Why it is not applied, in the active language; a server's own words stay as they are. */
function reason(status: RepositoryStatus): string | null {
  const { code, message } = status;
  if (code === null) return message;
  if (code === "failed") {
    const said = message?.trim() ?? "";
    // The one failure after which they are not: the agent says so.
    if (said.includes("reverting failed too")) return said;
    return t("repositoriesOn.failedBack", { reason: /[.!?]$/.test(said) ? said : `${said}.` });
  }
  if (code === "blocked") return message;
  return t(`repositoriesOn.reason.${code}`);
}

/** Its name, and under it where it is. */
function Name({ repository, note }: { repository: AssignedRepository; note?: string }) {
  const where = [repository.url, repository.suite, ...repository.components].filter(Boolean).join(" ");
  const more = [repository.delivery === "mirror" && t("repositoriesOn.throughMirror"), note].filter(Boolean).join(" · ");
  return (
    <>
      <div>{more ? `${repository.name} · ${more}` : repository.name}</div>
      <div className={styles.dim}>{where}</div>
    </>
  );
}

/** What the sections of a server and a site do alike. */
interface Actions {
  add: (repository: string) => Promise<unknown>;
  remove: (repository: string) => Promise<unknown>;
  retry: () => Promise<unknown>;
  refresh: () => void;
}

/** "Try again", in the head of a section where something failed. */
function Retry({ actions, onError }: { actions: Actions; onError: (error: string | null) => void }) {
  const [sending, setSending] = useState(false);
  const retry = async () => {
    setSending(true);
    onError(null);
    try {
      await actions.retry();
      actions.refresh();
    } catch (e) {
      onError(t("repositoriesOn.failed", { error: describeError(e) }));
    } finally {
      setSending(false);
    }
  };
  return (
    <Button disabled={sending} onClick={() => void retry()}>
      {sending ? t("repositoriesOn.retrying") : t("repositoriesOn.retry")}
    </Button>
  );
}

function Remove({ repository, actions }: { repository: AssignedRepository; actions: Actions }) {
  return (
    <InlineConfirm
      layout="row"
      trigger={t("repositoriesOn.remove")}
      triggerName={t("repositoriesOn.removeLabel", { name: repository.name })}
      title={t("repositoriesOn.removeTitle", { name: repository.name })}
      consequence={t("repositoriesOn.removeConsequence")}
      confirmLabel={t("repositoriesOn.removeConfirm")}
      pendingLabel={t("repositoriesOn.removing")}
      onConfirm={async () => {
        await actions.remove(repository.repository_id);
        actions.refresh();
      }}
      describeError={(e) => t("repositoriesOn.failed", { error: describeError(e) })}
    />
  );
}

/** Choosing one of the customer's repositories that is not there yet. */
function Add({
  customerId,
  family,
  taken,
  actions,
}: {
  customerId: string;
  /** Only this one's, for a server. */
  family?: Repository["family"];
  taken: string[];
  actions: Actions;
}) {
  const fetcher = useCallback((signal: AbortSignal) => api.customerRepositories(customerId, signal), [customerId]);
  const { data } = usePolledData(fetcher);
  const [chosen, setChosen] = useState("");
  const [saving, setSaving] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  if (!data) return null;
  const fitting = data.repositories.filter((r) => family === undefined || r.family === family);
  const free = fitting.filter((r) => !taken.includes(r.id));
  if (fitting.length === 0) {
    return (
      <div className={styles.form}>
        <p className={styles.note}>{t("repositoriesOn.noneYet")}</p>
        <FormActions>
          <ButtonLink href={NEW_REPOSITORY_PATH}>{t("repositoriesOn.create")}</ButtonLink>
        </FormActions>
      </div>
    );
  }
  if (free.length === 0) return <p className={styles.note}>{t("repositoriesOn.nothingToAdd")}</p>;
  // One added meanwhile, by someone else or from the site, is no longer a choice.
  const value = free.some((r) => r.id === chosen) ? chosen : "";
  const add = async (event: FormEvent) => {
    event.preventDefault();
    if (value === "") return;
    setSaving(true);
    setFailure(null);
    try {
      await actions.add(value);
      setChosen("");
      actions.refresh();
    } catch (e) {
      setFailure(t("repositoriesOn.failed", { error: describeError(e) }));
    } finally {
      setSaving(false);
    }
  };
  return (
    <form className={styles.form} onSubmit={add}>
      {failure && (
        <Banner tone="bad" role="alert">
          {failure}
        </Banner>
      )}
      <Field label={t("repositoriesOn.choose")}>
        <select className={fieldClass} value={value} onChange={(e) => setChosen(e.target.value)}>
          <option value="">{t("repositoriesOn.choosePlaceholder")}</option>
          {free.map((r) => (
            <option key={r.id} value={r.id}>
              {[r.name, r.suite || r.family].join(" · ")}
            </option>
          ))}
        </select>
      </Field>
      <FormActions>
        <Button variant="k" type="submit" disabled={saving || value === ""}>
          {saving ? t("repositoriesOn.adding") : t("repositoriesOn.add")}
        </Button>
      </FormActions>
    </form>
  );
}

type ServerRow = { key: string; status: RepositoryStatus; leaving: boolean } & (
  | { repository: ServerData["repositories"][number]; name?: undefined }
  | { repository?: undefined; name: string }
);

/** The section of a server's Updates tab: its own repositories and its site's (ADR-0238). */
export function ServerRepositories({ server }: { server: ServerDetail }) {
  const me = useMe();
  const id = server.id;
  const fetcher = useCallback((signal: AbortSignal) => api.serverRepositories(id, signal), [id]);
  const { data, error, refresh } = usePolledData(fetcher);
  const [failure, setFailure] = useState<string | null>(null);
  if (!data) {
    return <LoadState what={t("repositoriesOn.what")} error={error} onRetry={refresh} label={t("repositoriesOn.loading")} />;
  }
  const canChange = administersCustomer(me, server.customer_id);
  const actions: Actions = {
    add: (repository) => api.addServerRepository(id, repository),
    remove: (repository) => api.removeServerRepository(id, repository),
    retry: () => api.applyServerRepositories(id),
    refresh,
  };
  const rows: ServerRow[] = [
    ...data.repositories.map((r) => ({ key: r.repository_id, repository: r, status: r, leaving: false })),
    ...data.leaving.map((r) => ({ key: `leaving:${r.name}`, name: r.name, status: r, leaving: true })),
  ];
  const columns: Column<ServerRow>[] = [
    {
      key: "repository",
      header: t("repositoriesOn.column.repository"),
      className: styles.reason,
      cell: (r) =>
        r.repository ? (
          <Name repository={r.repository} note={r.repository.assigned_to === "site" ? t("repositoriesOn.fromSite") : undefined} />
        ) : (
          r.name
        ),
    },
    {
      key: "state",
      header: t("repositoriesOn.column.state"),
      className: styles.reason,
      cell: (r) => {
        const failed = r.status.state === "failed";
        const [text, tone] = r.leaving
          ? ([t(failed ? "repositoriesOn.state.leavingFailed" : "repositoriesOn.state.leaving"), failed ? "bad" : "info"] as const)
          : word(r.status);
        const why = reason(r.status);
        return (
          <>
            <Label tone={tone}>{text}</Label>
            {why && <div className={styles.dim}>{why}</div>}
          </>
        );
      },
    },
  ];
  const failed = rows.some((r) => r.status.state === "failed");
  return (
    <TableBox title={t("repositoriesOn.title")} actions={canChange && failed && <Retry actions={actions} onError={setFailure} />}>
      <div className={styles.body}>
        <p className={styles.note}>
          {rows.length === 0 ? t("repositoriesOn.none") : t("repositoriesOn.serverNote", { server: server.hostname })}
        </p>
        {failure && (
          <Banner tone="bad" role="alert">
            {failure}
          </Banner>
        )}
        {rows.length > 0 && (
          <DataTable
            bare
            label={t("repositoriesOn.title")}
            columns={columns}
            rows={rows}
            rowKey={(r) => r.key}
            rowActions={(r) =>
              canChange && r.repository?.assigned_to === "server" ? <Remove repository={r.repository} actions={actions} /> : null
            }
          />
        )}
        {canChange && (
          <Add
            customerId={server.customer_id}
            family={server.os_family === "rhel" ? "dnf" : "apt"}
            taken={data.repositories.map((r) => r.repository_id)}
            actions={actions}
          />
        )}
      </div>
    </TableBox>
  );
}

type SiteRepository = SiteData["repositories"][number];

/** Servers that will never take it are counted, not listed: a site often has several distributions. */
const unable = (status: RepositoryStatus) => status.code === "other_family" || status.code === "windows" || status.code === "no_package_updates";

/** Where a repository stands over the site, the worst first. */
function overSite(repository: SiteRepository): { text: string; tone: Tone; note: string | null } {
  const count = (state: RepositoryStatus["state"]) => repository.servers.filter((s) => s.state === state).length;
  const no = repository.servers.filter((s) => s.state === "impossible").length;
  const note = no > 0 ? t("repositoriesOn.site.unable", { count: no }) : null;
  if (count("failed") > 0) return { text: t("repositoriesOn.site.failed", { count: count("failed") }), tone: "bad", note };
  if (count("pending") > 0) return { text: t("repositoriesOn.site.pending", { count: count("pending") }), tone: "info", note };
  if (count("applied") > 0) return { text: t("repositoriesOn.site.applied", { count: count("applied") }), tone: "ok", note };
  return { text: t("repositoriesOn.site.nobody"), tone: "neutral", note: null };
}

/** The section of a site's page: what every server of it gets, and the servers still without. */
export function SiteRepositories({ site }: { site: Site }) {
  const me = useMe();
  const id = site.id;
  const fetcher = useCallback((signal: AbortSignal) => api.siteRepositories(id, signal), [id]);
  const { data, error, refresh } = usePolledData(fetcher);
  const [failure, setFailure] = useState<string | null>(null);
  if (!data) {
    return <LoadState what={t("repositoriesOn.what")} error={error} onRetry={refresh} label={t("repositoriesOn.loading")} />;
  }
  const canChange = administersCustomer(me, site.customer_id);
  const actions: Actions = {
    add: (repository) => api.addSiteRepository(id, repository),
    remove: (repository) => api.removeSiteRepository(id, repository),
    retry: () => api.applySiteRepositories(id),
    refresh,
  };
  const columns: Column<SiteRepository>[] = [
    {
      key: "repository",
      header: t("repositoriesOn.column.repository"),
      className: styles.reason,
      cell: (r) => <Name repository={r} />,
    },
    {
      key: "state",
      header: t("repositoriesOn.column.state"),
      className: styles.reason,
      cell: (r) => {
        const { text, tone, note } = overSite(r);
        return (
          <>
            <Label tone={tone}>{text}</Label>
            {note && <div className={styles.dim}>{note}</div>}
          </>
        );
      },
    },
  ];
  const missing = data.repositories.flatMap((repository) =>
    repository.servers.filter((s) => s.state !== "applied" && !unable(s)).map((server) => ({ repository, server })),
  );
  const missingColumns: Column<(typeof missing)[number]>[] = [
    {
      key: "server",
      header: t("repositoriesOn.column.server"),
      cell: (r) => <Link href={serverHref(r.server.id, "updates")}>{r.server.hostname}</Link>,
    },
    { key: "repository", header: t("repositoriesOn.column.repository"), cell: (r) => r.repository.name },
    {
      key: "state",
      header: t("repositoriesOn.column.state"),
      cell: (r) => {
        const [text, tone] = word(r.server);
        return <Label tone={tone}>{text}</Label>;
      },
    },
    {
      key: "details",
      header: t("repositoriesOn.column.details"),
      className: styles.reason,
      cell: (r) => <span className={styles.dim}>{reason(r.server)}</span>,
    },
  ];
  const failed = missing.some((r) => r.server.state === "failed");
  return (
    <TableBox title={t("repositoriesOn.title")} actions={canChange && failed && <Retry actions={actions} onError={setFailure} />}>
      <div className={styles.body}>
        <p className={styles.note}>
          {data.repositories.length === 0 ? t("repositoriesOn.none") : t("repositoriesOn.siteNote", { site: site.name })}
        </p>
        {failure && (
          <Banner tone="bad" role="alert">
            {failure}
          </Banner>
        )}
        {data.repositories.length > 0 && (
          <DataTable
            bare
            label={t("repositoriesOn.title")}
            columns={columns}
            rows={data.repositories}
            rowKey={(r) => r.repository_id}
            rowActions={(r) => (canChange ? <Remove repository={r} actions={actions} /> : null)}
          />
        )}
        {missing.length > 0 && (
          <>
            <h3 className={styles.subtitle}>{t("repositoriesOn.site.missing")}</h3>
            <DataTable
              bare
              label={t("repositoriesOn.site.missing")}
              columns={missingColumns}
              rows={missing}
              rowKey={(r) => `${r.repository.repository_id}:${r.server.id}`}
            />
          </>
        )}
        {canChange && <Add customerId={site.customer_id} taken={data.repositories.map((r) => r.repository_id)} actions={actions} />}
      </div>
    </TableBox>
  );
}
