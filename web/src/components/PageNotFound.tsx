"use client";

import { ButtonLink } from "@/components/ui/Button";
import { Page } from "@/components/ui/Page";
import { EmptyState, PageHeader } from "@/components/ui/PageState";
import { t } from "@/i18n";

/** What an address without a page shows, inside the app shell. */
export function PageNotFound() {
  return (
    <Page>
      <PageHeader title={t("pages.notFound")} />
      <EmptyState
        actions={
          <ButtonLink href="/" variant="k">
            {t("ui.page.backToFleet")}
          </ButtonLink>
        }
      >
        {t("ui.page.noSuchPage")}
      </EmptyState>
    </Page>
  );
}
