"use client";

import { useSearchParams } from "next/navigation";
import { useCallback, useState } from "react";

import { LoadState } from "@/components/LoadState";
import { ButtonLink } from "@/components/ui/Button";
import { Card, ListRow, RowList } from "@/components/ui/Card";
import { foldText } from "@/components/ui/Combobox";
import { BackLink } from "@/components/ui/Form";
import { Page } from "@/components/ui/Page";
import { EmptyState, PageHeader } from "@/components/ui/PageState";
import { SearchField } from "@/components/ui/SearchField";
import { t } from "@/i18n";
import { type Me, api } from "@/lib/api";
import { administersCustomer, useMe } from "@/lib/me";
import { type Product, productsOf } from "@/lib/repositories";
import { NEW_REPOSITORY_PATH, REPOSITORIES_PATH } from "@/lib/routes";
import { usePolledData } from "@/lib/usePolledData";

import { CustomForm } from "./CustomForm";
import { NoRepositories } from "./fields";
import styles from "./Repositories.module.css";
import { TemplateForm } from "./TemplateForm";

/** Templates come with the server's version: they do not change between two polls. */
const TEMPLATES_MS = 60 * 60_000;

const productHref = (id: string) => `${NEW_REPOSITORY_PATH}?product=${encodeURIComponent(id)}`;

/** `/repositories/new/`: the list of software, then the form of the one chosen in the address. */
export function AddRepositoryPage() {
  const me = useMe();
  if (!me || !administersCustomer(me)) return <NoRepositories />;
  return <AddRepository me={me} />;
}

function AddRepository({ me }: { me: Me }) {
  const params = useSearchParams();
  const load = useCallback(
    async (signal: AbortSignal) => {
      const [{ templates }, { customers }] = await Promise.all([api.repositoryTemplates(signal), api.customers(signal)]);
      return { products: productsOf(templates), customers: customers.filter((c) => administersCustomer(me, c.id)) };
    },
    [me],
  );
  const { data, error, refresh } = usePolledData(load, { intervalMs: TEMPLATES_MS });
  const product = data?.products.find((p) => p.id === params.get("product"));

  const custom = params.has("custom");

  return (
    <Page>
      {product || custom ? (
        <BackLink href={NEW_REPOSITORY_PATH}>{t("repositories.add.back")}</BackLink>
      ) : (
        <BackLink href={REPOSITORIES_PATH}>{t("repositories.title")}</BackLink>
      )}
      <PageHeader
        title={t("repositories.add")}
        actions={
          !product &&
          !custom && <ButtonLink href={`${NEW_REPOSITORY_PATH}?custom=1`}>{t("repositories.add.other")}</ButtonLink>
        }
        sub={!product && !custom && <p className={styles.sub}>{t("repositories.add.intro")}</p>}
      />
      {!data ? (
        <LoadState what={t("repositories.add.what")} error={error} onRetry={refresh} />
      ) : product ? (
        <TemplateForm key={product.id} me={me} product={product} customers={data.customers} />
      ) : custom ? (
        <CustomForm me={me} customers={data.customers} />
      ) : (
        <Products products={data.products} />
      )}
    </Page>
  );
}

function Products({ products }: { products: Product[] }) {
  const [query, setQuery] = useState("");
  const words = foldText(query).split(/\s+/).filter(Boolean);
  const shown = products.filter((p) => {
    const text = foldText(`${p.name} ${p.vendor} ${p.about}`);
    return words.every((w) => text.includes(w));
  });
  return (
    <>
      <div>
        <SearchField
          label={t("repositories.add.search")}
          placeholder={t("repositories.add.searchPlaceholder")}
          width={360}
          value={query}
          onChange={(e) => setQuery(e.target.value)}
        />
      </div>
      {shown.length === 0 ? (
        <EmptyState>{t("repositories.add.noMatch")}</EmptyState>
      ) : (
        <Card flush>
          <RowList>
            {shown.map((p) => (
              <ListRow key={p.id} title={p.name} description={p.about} href={productHref(p.id)} />
            ))}
          </RowList>
        </Card>
      )}
    </>
  );
}
