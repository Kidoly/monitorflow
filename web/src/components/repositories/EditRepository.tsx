"use client";

import { useSearchParams } from "next/navigation";
import { useCallback } from "react";

import { LoadState } from "@/components/LoadState";
import { ButtonLink } from "@/components/ui/Button";
import { BackLink } from "@/components/ui/Form";
import { Page } from "@/components/ui/Page";
import { LoadingBlock, NoPermission, NotFound, PageHeader } from "@/components/ui/PageState";
import { t } from "@/i18n";
import { ApiError, type Repository, api } from "@/lib/api";
import { useMe } from "@/lib/me";
import { changesRepository } from "@/lib/repositories";
import { REPOSITORIES_PATH } from "@/lib/routes";
import { usePolledData } from "@/lib/usePolledData";
import { UUID } from "@/lib/uuid";

import { CustomForm } from "./CustomForm";

async function load(id: string, signal: AbortSignal): Promise<Repository | null> {
  try {
    return await api.repository(id, signal);
  } catch (e) {
    if (e instanceof ApiError && e.status === 404) return null;
    throw e;
  }
}

/** `/repositories/edit/?id=…`: the form of one repository, for those who may change it. */
export function EditRepositoryPage() {
  const me = useMe();
  const id = useSearchParams().get("id") ?? "";
  const valid = UUID.test(id);
  const { data, error, refresh } = usePolledData(
    useCallback((signal: AbortSignal) => load(id, signal), [id]),
    // The form keeps what it first loaded: polling would change nothing on screen.
    { enabled: valid, intervalMs: 60 * 60_000 },
  );
  if (!valid || data === null) {
    return (
      <NotFound
        title={t("repositories.change.gone")}
        actions={<ButtonLink href={REPOSITORIES_PATH}>{t("repositories.title")}</ButtonLink>}
      />
    );
  }
  if (!me) return <LoadingBlock />;
  if (data && !changesRepository(me, data)) return <NoPermission title={t("repositories.change.refused")} />;
  return (
    <Page>
      <BackLink href={REPOSITORIES_PATH}>{t("repositories.title")}</BackLink>
      {data ? (
        <>
          <PageHeader title={t("repositories.change.title", { name: data.name })} />
          <CustomForm key={data.id} me={me} customers={[]} existing={data} />
        </>
      ) : (
        <LoadState what={t("repositories.change.what")} error={error} onRetry={refresh} />
      )}
    </Page>
  );
}
