"use client";

import { type FormEvent, useState } from "react";

import { BackButton } from "@/components/fleetSettings/ui/Form";
import fleet from "@/components/fleetSettings/Fleet.module.css";
import { Button, fieldClass } from "@/components/ui/Button";
import { cx } from "@/components/ui/cx";
import { type Column, DataTable, PrimaryCell } from "@/components/ui/DataTable";
import { Field, FieldGroup, FormActions, FormCard } from "@/components/ui/Form";
import { InlineConfirm } from "@/components/ui/InlineConfirm";
import { EmptyState, ErrorState, LoadingBlock, PageHeader, RefreshLine, StaleBanner } from "@/components/ui/PageState";
import { Pill, Pills } from "@/components/ui/Pill";
import { RowMenu } from "@/components/ui/RowMenu";
import { t } from "@/i18n";
import { type Customer, type Me, type Site, type Tag, type TagColor, type TagRequest, TAG_COLORS, api, describeError } from "@/lib/api";
import { administersCustomer, administersEverything, multiCustomer } from "@/lib/me";
import { tagHref } from "@/lib/routes";
import { useScope } from "@/lib/scope";
import { usePolledData } from "@/lib/usePolledData";

import admin from "./AdminPages.module.css";
import { AdminLayout } from "./AdminLayout";
import { TagDot, colorName } from "./TagBadge";
import { type RuleDraft, TagRulesEditor, draftOfRule, rulesOf } from "./TagRules";
import styles from "./Tags.module.css";

/** The owner of a global tag in the form's customer list. */
const EVERY = "*";

interface Draft {
  owner: string;
  rules: RuleDraft[];
  name: string;
  color: TagColor;
  description: string;
  priority: string;
}

/** Who may own a new tag made by `me`: every customer for a global administrator, then the customers it administers. */
export function ownersOf(me: Me, customers: Customer[]): { id: string; name: string }[] {
  return [
    ...(administersEverything(me) ? [{ id: EVERY, name: t("tags.global") }] : []),
    ...customers.filter((c) => administersCustomer(me, c.id)).map((c) => ({ id: c.id, name: c.name })),
  ];
}

/** The draft as the API takes it, or why not. A change keeps the tag's customer. */
export function tagRequestOf(draft: Draft, tag: Tag | null): TagRequest | string {
  const name = draft.name.trim();
  if (!name) return t("tags.form.noName");
  const priority = draft.priority.trim();
  if (!/^\d{1,3}$/.test(priority) || Number(priority) > 100) return t("tags.form.badPriority");
  return {
    ...(!tag && { customer_id: draft.owner === EVERY ? null : draft.owner }),
    name,
    color: draft.color,
    description: draft.description.trim(),
    priority: Number(priority),
    rules: rulesOf(draft.rules),
  };
}

function TagForm({
  tag,
  owners,
  sites,
  defaultOwner,
  showOwner,
  onSaved,
  onCancel,
}: {
  tag: Tag | null;
  owners: { id: string; name: string }[];
  sites: Site[];
  defaultOwner: string;
  showOwner: boolean;
  onSaved: () => void;
  onCancel: () => void;
}) {
  const [draft, setDraft] = useState<Draft>(() => ({
    owner: defaultOwner,
    rules: (tag?.rules ?? []).map(draftOfRule),
    name: tag?.name ?? "",
    color: tag?.color ?? "gray",
    description: tag?.description ?? "",
    priority: String(tag?.priority ?? 50),
  }));
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const set = <K extends keyof Draft>(key: K, value: Draft[K]) => setDraft((d) => ({ ...d, [key]: value }));
  const submit = async (event: FormEvent) => {
    event.preventDefault();
    const request = tagRequestOf(draft, tag);
    if (typeof request === "string") {
      setError(request);
      return;
    }
    setBusy(true);
    setError(null);
    try {
      if (tag) await api.updateTag(tag.id, request);
      else await api.createTag(request);
      onSaved();
    } catch (e) {
      setError(describeError(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <FormCard title={tag ? t("tags.form.change", { name: tag.name }) : t("tags.form.new")} onSubmit={submit} noValidate wide>
      {showOwner && !tag && (
        <Field label={t("tags.form.owner")} hint={owners.some((o) => o.id === EVERY) ? t("tags.form.ownerHint") : undefined}>
          <select
            className={fieldClass}
            value={draft.owner}
            // A site of the customer left behind would not fit the new one.
            onChange={(e) => setDraft((d) => ({ ...d, owner: e.target.value, rules: d.rules.map((r) => ({ ...r, site: "" })) }))}
          >
            {owners.map((o) => (
              <option key={o.id} value={o.id}>
                {o.name}
              </option>
            ))}
          </select>
        </Field>
      )}
      <Field label={t("tags.form.name")} hint={t("tags.form.nameHint")}>
        <input
          className={fieldClass}
          maxLength={64}
          value={draft.name}
          placeholder={t("tags.form.namePlaceholder")}
          onChange={(e) => set("name", e.target.value)}
        />
      </Field>
      <FieldGroup label={t("tags.form.color")}>
        <Pills>
          {TAG_COLORS.map((color) => (
            <Pill key={color} pressed={draft.color === color} onClick={() => set("color", color)}>
              <TagDot color={color} />
              {colorName(color)}
            </Pill>
          ))}
        </Pills>
      </FieldGroup>
      <Field label={t("tags.form.description")} optional={t("tags.form.optional")}>
        <input className={fieldClass} maxLength={500} value={draft.description} onChange={(e) => set("description", e.target.value)} />
      </Field>
      <Field label={t("tags.form.priority")} hint={t("tags.form.priorityHint")}>
        <input
          className={cx(fieldClass, styles.priority)}
          inputMode="numeric"
          value={draft.priority}
          onChange={(e) => set("priority", e.target.value)}
        />
      </Field>
      <TagRulesEditor
        rules={draft.rules}
        onChange={(rules) => set("rules", rules)}
        customerId={tag ? tag.customer_id : draft.owner === EVERY ? null : draft.owner}
        sites={sites}
      />
      {error && (
        <p className={admin.formError} role="alert">
          {error}
        </p>
      )}
      <FormActions>
        <Button type="submit" variant="k" disabled={busy}>
          {busy ? t("tags.form.saving") : tag ? t("tags.form.save") : t("tags.form.create")}
        </Button>
        <Button variant="ghost" onClick={onCancel} disabled={busy}>
          {t("tags.form.cancel")}
        </Button>
      </FormActions>
    </FormCard>
  );
}

const loadTags = (signal: AbortSignal) => api.tags(signal);

/** `/settings/tags/`: the tags the user sees, and a way to make and change those it manages. */
export function TagsPage() {
  return <AdminLayout>{(me) => <Tags me={me} />}</AdminLayout>;
}

function Tags({ me }: { me: Me }) {
  const scope = useScope();
  const multi = multiCustomer(me);
  const { data, error, refresh, stale, updatedAt, failures } = usePolledData(loadTags, { intervalMs: 60_000 });
  const [editing, setEditing] = useState<Tag | "new" | null>(null);
  const [removing, setRemoving] = useState<string | null>(null);
  const [places, setPlaces] = useState<{ customers: Customer[]; sites: Site[] } | null>(null);
  const canAdd = administersCustomer(me);
  const tags = (data?.tags ?? []).filter((g) => !scope.customerId || g.customer_id === null || g.customer_id === scope.customerId);

  const open = (target: Tag | "new") => {
    setEditing(target);
    if (!places)
      void Promise.all([api.customers(), api.sites()])
        .then(([c, s]) => setPlaces({ customers: c.customers, sites: s.sites }))
        .catch(() => setPlaces({ customers: [], sites: [] }));
  };
  const saved = () => {
    setEditing(null);
    refresh();
  };

  if (editing !== null) {
    const owners = ownersOf(me, places?.customers ?? []);
    const owner = owners.find((o) => o.id === scope.customerId) ?? owners[0];
    return (
      <div className={cx(fleet.page, fleet.narrow)}>
        <BackButton onClick={() => setEditing(null)}>{t("tags.title")}</BackButton>
        {places === null ? (
          <LoadingBlock />
        ) : (
          <TagForm
            tag={editing === "new" ? null : editing}
            owners={owners}
            sites={places.sites}
            defaultOwner={owner?.id ?? EVERY}
            showOwner={multi}
            onSaved={saved}
            onCancel={() => setEditing(null)}
          />
        )}
      </div>
    );
  }

  const columns: Column<Tag>[] = [
    {
      key: "tag",
      header: t("tags.column.tag"),
      cell: (g) => (
        <PrimaryCell
          title={
            <span className={styles.pageTitle}>
              <TagDot color={g.color} />
              {g.name}
            </span>
          }
          href={tagHref(g.id)}
          sub={g.description || undefined}
        />
      ),
      sortValue: (g) => g.name,
    },
    ...(multi
      ? [
          {
            key: "owner",
            header: t("tags.column.owner"),
            cell: (g: Tag) => g.customer_name ?? t("tags.global"),
            sortValue: (g: Tag) => g.customer_name ?? "",
          },
        ]
      : []),
    {
      key: "servers",
      header: t("tags.column.servers"),
      cell: (g) => g.server_count,
      sortValue: (g) => g.server_count,
    },
    {
      key: "putBy",
      header: t("tags.column.putBy"),
      cell: (g) =>
        g.rules === null ? t("tags.rulesHidden") : g.rules.length > 0 ? t("tags.byRules", { count: g.rules.length }) : t("tags.byHand"),
    },
    {
      key: "priority",
      header: t("tags.column.priority"),
      cell: (g) => g.priority,
      sortValue: (g) => g.priority,
    },
  ];

  return (
    <div className={fleet.page}>
      <PageHeader
        title={t("tags.title")}
        meta={data || error ? <RefreshLine updatedAt={updatedAt} stale={stale} intervalMs={60_000} /> : undefined}
        actions={
          canAdd && (
            <Button variant="k" onClick={() => open("new")}>
              {t("tags.add")}
            </Button>
          )
        }
        sub={<p className={fleet.description}>{t("tags.intro")}</p>}
      />
      {stale && updatedAt && <StaleBanner error={describeError(error)} updatedAt={updatedAt} failures={failures} onRetry={refresh} />}
      {!data && error ? (
        <ErrorState what={t("tags.what")} error={describeError(error)} onRetry={refresh} />
      ) : !data ? (
        <LoadingBlock label={t("tags.loading")} />
      ) : tags.length === 0 ? (
        <EmptyState>{t("tags.empty")}</EmptyState>
      ) : (
        <DataTable
          label={t("tags.title")}
          columns={columns}
          rows={tags}
          rowKey={(g) => g.id}
          rowActions={(g) =>
            g.can_change && (
              <RowMenu
                label={t("tags.actions", { name: g.name })}
                items={[
                  { label: t("tags.change"), onSelect: () => open(g) },
                  {
                    label: t("tags.remove"),
                    onSelect: () => setRemoving(g.id),
                    danger: true,
                  },
                ]}
              />
            )
          }
          rowDetail={(g) =>
            removing === g.id && (
              <InlineConfirm
                layout="row"
                trigger={t("tags.remove")}
                title={t("tags.removeTitle", { name: g.name })}
                consequence={g.server_count === 0 ? t("tags.removeUnused") : t("tags.removeConsequence", { count: g.server_count })}
                confirmLabel={t("tags.removeConfirm")}
                describeError={describeError}
                onClose={() => setRemoving(null)}
                onConfirm={async () => {
                  await api.removeTag(g.id);
                  refresh();
                }}
              />
            )
          }
        />
      )}
    </div>
  );
}
