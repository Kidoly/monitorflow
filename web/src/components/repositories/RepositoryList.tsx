"use client";

import { useSearchParams } from "next/navigation";
import { useState } from "react";

import { LoadState } from "@/components/LoadState";
import { ButtonLink } from "@/components/ui/Button";
import { type Column, DataTable, PrimaryCell } from "@/components/ui/DataTable";
import { FilterBar, NoMatches } from "@/components/ui/FilterBar";
import { InlineConfirm } from "@/components/ui/InlineConfirm";
import { Page } from "@/components/ui/Page";
import { Banner, EmptyState, PageHeader, RefreshLine, StaleBanner } from "@/components/ui/PageState";
import { RowMenu, type RowMenuItem } from "@/components/ui/RowMenu";
import { Label } from "@/components/ui/StatusLabel";
import type { Tone } from "@/components/ui/tone";
import { t } from "@/i18n";
import { type Me, type Mirror, type Repository, api, describeError } from "@/lib/api";
import { administersCustomer, administersEverything, multiCustomer, useMe } from "@/lib/me";
import { changesRepository, fingerprintText, sourceText } from "@/lib/repositories";
import { NEW_REPOSITORY_PATH, mirrorHref, repositoryHref } from "@/lib/routes";
import { usePolledData } from "@/lib/usePolledData";

import { NoRepositories } from "./fields";
import { InstallOn, type Sent } from "./InstallOn";
import styles from "./Repositories.module.css";

const RUN_TONES = { succeeded: "ok", running: "info", failed: "bad", never: "neutral" } satisfies Record<string, Tone>;

/** Where the copy of a mirrored repository stands. */
function MirrorState({ mirror }: { mirror: Mirror | undefined }) {
  if (!mirror) return <Label tone="warn">{t("repositories.mirror.gone")}</Label>;
  if (mirror.deleting_at) return <Label tone="info">{t("repositories.mirror.removing")}</Label>;
  const state = mirror.last_run?.state ?? "never";
  return <Label tone={RUN_TONES[state]}>{t(`repositories.mirror.${state}`)}</Label>;
}

/** `/repositories/`: whoever administers a customer; only global administrators change those of a mirror (ADR-0238). */
export function RepositoryListPage() {
  const me = useMe();
  if (!me || !administersCustomer(me)) return <NoRepositories />;
  return <RepositoryList me={me} />;
}

function RepositoryList({ me }: { me: Me }) {
  const { data, error, stale, failures, updatedAt, refresh } = usePolledData(api.repositories);
  // Mirrors are the global administrators': others only read that a mirror copies it.
  const mirrors = usePolledData(api.mirrors, { enabled: administersEverything(me) }).data?.mirrors;
  const showCustomers = multiCustomer(me);
  const customers = usePolledData(api.customers, { enabled: showCustomers }).data?.customers;
  const [removing, setRemoving] = useState<string | null>(null);
  const params = useSearchParams();
  const search = (params.get("q") ?? "").trim().toLowerCase();
  const addedId = params.get("added");
  const added = data?.repositories.find((r) => r.id === addedId);
  // One just added goes on with where to install it.
  const [installing, setInstalling] = useState<string | null>(addedId);
  const toInstall = data?.repositories.find((r) => r.id === installing);
  const [sent, setSent] = useState<Sent | null>(null);
  const addButton = (
    <ButtonLink variant="k" href={NEW_REPOSITORY_PATH}>
      <span aria-hidden="true">+</span> {t("repositories.add")}
    </ButtonLink>
  );

  const header = (
    <PageHeader
      title={t("repositories.title")}
      meta={(updatedAt !== null || error !== null) && <RefreshLine updatedAt={updatedAt} stale={stale} />}
      actions={data && data.repositories.length > 0 && addButton}
      sub={<p className={styles.sub}>{t("repositories.intro")}</p>}
    />
  );
  if (!data || !updatedAt) {
    return (
      <Page>
        {header}
        <LoadState what={t("repositories.what")} error={error} onRetry={refresh} forbidden={t("repositories.role.title")} />
      </Page>
    );
  }

  const columns: Column<Repository>[] = [
    {
      key: "name",
      header: t("repositories.column.name"),
      sortValue: (r) => r.name,
      cell: (r) => <PrimaryCell title={r.name} sub={<span className={styles.source}>{sourceText(r)}</span>} />,
    },
    {
      key: "delivery",
      header: t("repositories.column.delivery"),
      sortValue: (r) => r.delivery,
      cell: (r) => (
        <>
          {[t(`repositories.delivery.${r.delivery}`), r.credentials && t("repositories.login")].filter(Boolean).join(", ")}
          {r.delivery === "mirror" && mirrors && (
            <span className={styles.state}>
              <MirrorState mirror={mirrors.find((m) => m.id === r.mirror_id)} />
            </span>
          )}
        </>
      ),
    },
    {
      key: "key",
      header: t("repositories.column.key"),
      cell: (r) => (
        <>
          <span className={styles.keyOwner}>{r.key.user_ids[0]}</span>
          <span className={styles.fingerprint}>{fingerprintText(r.key.fingerprint)}</span>
        </>
      ),
    },
  ];
  if (showCustomers) {
    const customerName = (id: string | null) =>
      id === null ? t("repositories.allCustomers") : (customers?.find((c) => c.id === id)?.name ?? "");
    columns.splice(1, 0, {
      key: "customer",
      header: t("repositories.column.customer"),
      sortValue: (r) => customerName(r.customer_id),
      cell: (r) => customerName(r.customer_id),
    });
  }

  const rows = data.repositories.filter((r) => `${r.name} ${sourceText(r)}`.toLowerCase().includes(search));
  /** One form at a time. */
  const open = (which: (id: string) => void, id: string) => {
    setInstalling(null);
    setRemoving(null);
    setSent(null);
    which(id);
  };
  const items = (r: Repository): RowMenuItem[] => [
    { label: t("repositories.install.action"), onSelect: () => open(setInstalling, r.id) },
    ...(changesRepository(me, r) ? changing(r) : []),
  ];
  const changing = (r: Repository): RowMenuItem[] => [
    { label: t("repositories.change"), href: repositoryHref(r.id) },
    ...(mirrors?.some((m) => m.id === r.mirror_id) ? [{ label: t("repositories.openMirror"), href: mirrorHref(r.mirror_id!) }] : []),
    { label: t("repositories.remove"), onSelect: () => open(setRemoving, r.id), danger: true },
  ];

  return (
    <Page>
      {header}
      {stale && <StaleBanner error={describeError(error)} updatedAt={updatedAt} failures={failures} onRetry={refresh} />}
      {sent ? (
        <Banner tone="ok" role="status">
          <div className={styles.sent}>
            {t("repositories.install.done", { name: sent.repository, place: sent.place })}
            <ButtonLink size="small" href={sent.href}>
              {t("repositories.install.follow")}
            </ButtonLink>
          </div>
        </Banner>
      ) : (
        added && (
          <Banner tone="ok" role="status">
            {t("repositories.added", { name: added.name })} {installing === added.id && t("repositories.added.next")}
          </Banner>
        )
      )}
      {data.repositories.length === 0 ? (
        <EmptyState title={t("repositories.empty.title")} actions={addButton}>{t("repositories.empty.text")}</EmptyState>
      ) : (
        <>
          {toInstall && (
            <InstallOn
              key={toInstall.id}
              me={me}
              repository={toInstall}
              onCancel={() => setInstalling(null)}
              onDone={(place) => {
                setInstalling(null);
                setSent(place);
              }}
            />
          )}
          <FilterBar
            label={t("repositories.search")}
            filters={[]}
            search={{ name: "q", label: t("repositories.search"), placeholder: t("repositories.searchPlaceholder"), width: 280 }}
          />
          {rows.length === 0 ? (
            <NoMatches names={["q"]}>{t("repositories.noMatch")}</NoMatches>
          ) : (
            <DataTable
              label={t("repositories.title")}
              columns={columns}
              rows={rows}
              rowKey={(r) => r.id}
              rowActions={(r) => <RowMenu label={t("repositories.actions", { name: r.name })} items={items(r)} />}
              rowDetail={(r) =>
                removing === r.id && (
                  <InlineConfirm
                    layout="row"
                    trigger={t("repositories.remove")}
                    title={t("repositories.removeTitle", { name: r.name })}
                    consequence={t(`repositories.removeText.${r.delivery}`)}
                    confirmLabel={t("repositories.removeConfirm")}
                    describeError={describeError}
                    onClose={() => setRemoving(null)}
                    onConfirm={async () => {
                      await api.removeRepository(r.id);
                      refresh();
                    }}
                  />
                )
              }
            />
          )}
        </>
      )}
    </Page>
  );
}
