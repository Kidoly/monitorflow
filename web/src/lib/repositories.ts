// Package repositories without React (ADR-0238).

import { activeLocale } from "@/i18n/locale";

import type { Me, Repository, RepositoryDelivery, RepositoryTemplate, Server, Site, TemplateRelease } from "./api";
import { administersCustomer, administersEverything } from "./me";
import { upstreamText } from "./mirrors";
import { runsAgent } from "./serverState";

/** Whether `me` changes and removes `repository`: a mirrored one is shared by every customer. UX only: the API decides. */
export function changesRepository(me: Me | null, repository: Repository): boolean {
  return repository.customer_id === null ? administersEverything(me) : administersCustomer(me, repository.customer_id);
}

/**
 * The sites and servers `me` can give `repository` to: those of its
 * customer, or of every customer for a mirrored one, and only servers of
 * its package format. A site without one is left out. UX only: the API
 * decides.
 */
export function placesFor(me: Me | null, repository: Repository, sites: readonly Site[], servers: readonly Server[]) {
  const mine = (p: { customer_id: string }) =>
    (repository.customer_id === null || repository.customer_id === p.customer_id) && administersCustomer(me, p.customer_id);
  const family = repository.family === "apt" ? "debian" : "rhel";
  const able = servers.filter((s) => mine(s) && runsAgent(s) && !s.revoked_at && s.package_updates !== false && s.os_family === family);
  const withOne = new Set(able.map((s) => s.site_id));
  return {
    sites: sites.filter((s) => withOne.has(s.id)).sort((a, b) => a.name.localeCompare(b.name)),
    servers: able.sort((a, b) => a.hostname.localeCompare(b.hostname)),
  };
}

/** "9DC8 5822 9FC7 DD38…": groups of four digits, as vendors print fingerprints. */
export function fingerprintText(fingerprint: string): string {
  return fingerprint.replace(/(.{4})(?=.)/g, "$1 ");
}

/** "download.docker.com/linux/debian · trixie · stable" */
export function sourceText({ url, suite, components }: Pick<Repository, "url" | "suite" | "components">): string {
  return [upstreamText(url), suite, components.join(" ")].filter(Boolean).join(" · ");
}

/** `text` in the active language. */
export function localized(text: { en: string; fr: string }): string {
  return text[activeLocale()];
}

/** What a person looks for, such as "Docker CE", with the templates that serve it. */
export interface Product {
  /** Its name in the page's address: `docker-ce`. */
  id: string;
  name: string;
  vendor: string;
  about: string;
  templates: RepositoryTemplate[];
}

const slug = (name: string) =>
  name
    .toLowerCase()
    .replace(/[^a-z0-9.]+/g, "-")
    .replace(/^-+|-+$/g, "");

/** The products of `templates`, by name. */
export function productsOf(templates: readonly RepositoryTemplate[]): Product[] {
  const products = new Map<string, Product>();
  for (const template of templates) {
    const id = slug(template.product.en);
    const product = products.get(id);
    if (product) product.templates.push(template);
    else {
      const [name, about] = [localized(template.product), localized(template.about)];
      products.set(id, { id, name, vendor: template.vendor, about, templates: [template] });
    }
  }
  return [...products.values()].sort((a, b) => a.name.localeCompare(b.name, undefined, { numeric: true }));
}

/** Families of distributions in the order people look for them. */
const FAMILIES = ["debian", "ubuntu", "rhel", "el", "rocky", "alma", "centos"];

/** The distributions `product` serves, newest first in each family. */
export function releasesOf(product: Product): TemplateRelease[] {
  const releases = new Map(product.templates.flatMap((t) => t.releases).map((r) => [r.id, r]));
  const rank = (r: TemplateRelease) => FAMILIES.indexOf(r.id.replace(/-[^-]*$/, ""));
  return [...releases.values()].sort(
    (a, b) => rank(a) - rank(b) || b.id.localeCompare(a.id, undefined, { numeric: true }),
  );
}

/** The templates of `product` serving the distribution `release`: one, or one per version. */
export function templatesFor(product: Product, release: string): RepositoryTemplate[] {
  return product.templates.filter((t) => t.releases.some((r) => r.id === release));
}

/** Why a mirror cannot copy it: `flat` for apt without suites, `variables` for a dnf URL naming several releases. */
export function mirrorProblem(source: { url: string; suite: string }): "flat" | "variables" | null {
  if (source.suite.endsWith("/")) return "flat";
  return source.url.includes("$") ? "variables" : null;
}

export const ARCHITECTURES = ["x86_64", "aarch64"] as const;
export type Architecture = (typeof ARCHITECTURES)[number];

/** What `template` gives for the distribution `release`: a mirror copies one release and architecture, so its dnf URL names them. */
export function sourceOf(
  template: RepositoryTemplate,
  release: TemplateRelease,
  delivery: RepositoryDelivery,
  architecture: Architecture,
): { url: string; suite: string; components: string[]; architectures: string[] } {
  const url =
    delivery === "direct"
      ? release.url
      : release.url
          .replace("$releasever_major.$releasever_minor", release.releasever)
          .replace(/\$releasever(_major)?\b/, release.releasever)
          .replace("$basearch", architecture)
          .replace("$arch", architecture);
  return { url, suite: release.suite, components: template.components, architectures: template.architectures };
}

/** The name of `template` without its distributions, which the person has already chosen: "Kubernetes 1.38". */
export function versionName(template: RepositoryTemplate): string {
  return localized(template.name).replace(/ (for|pour) (Debian|Ubuntu|RHEL|CentOS|Rocky|AlmaLinux)\b.*$/, "");
}

/** The other distributions a direct repository serves as it is, dnf filling the release in the URL by itself. */
export function alsoServes(template: RepositoryTemplate, release: TemplateRelease): TemplateRelease[] {
  if (template.family !== "dnf") return [];
  return template.releases.filter((r) => r.id !== release.id && r.url === release.url);
}

/** A name for the repository of `template` on `release`: "Docker CE, Debian 13". */
export function defaultName(
  product: Product,
  template: RepositoryTemplate,
  release: TemplateRelease,
  delivery: RepositoryDelivery,
): string {
  if (delivery === "direct" && alsoServes(template, release).length > 0) return localized(template.name);
  // Several versions for one distribution: the product alone would name them all.
  const name = templatesFor(product, release.id).length > 1 ? versionName(template) : product.name;
  return `${name}, ${release.name.split(",")[0]}`;
}

/** What a vendor's `deb [arch=amd64 signed-by=…] URL suite component…` line says; null for any other text. */
export function parseAptLine(
  line: string,
): { url: string; suite: string; components: string[]; architectures: string[] } | null {
  const match = line.trim().match(/^deb\s+(?:\[([^\]]*)\]\s+)?(\S+)\s+(\S+)((?:\s+\S+)*)$/);
  if (!match) return null;
  const [, options = "", url, suite, components] = match;
  const arch = options.match(/(?:^|\s)arch=(\S+)/)?.[1];
  return { url: url!, suite: suite!, components: words(components!), architectures: arch ? arch.split(",") : [] };
}

/** "main contrib, extra" as a list. */
export function words(text: string): string[] {
  return text.split(/[\s,]+/).filter(Boolean);
}
