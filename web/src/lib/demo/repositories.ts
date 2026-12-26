// The demo's package repositories (ADR-0238) and a few of the server's
// templates, with their vendors' real addresses and fingerprints.

import type { Repository, RepositoryKey, RepositoryKeyLookup, RepositoryTemplate, TemplateRelease } from "../api";

import { MIRRORS } from "./data";
import { CUSTOMER, demoId } from "./fleet";
import { DAY, ago } from "./time";

const CODENAMES: Record<string, [string, string]> = {
  "debian-13": ["Debian 13", "trixie"],
  "debian-12": ["Debian 12", "bookworm"],
  "ubuntu-26.04": ["Ubuntu 26.04", "resolute"],
  "ubuntu-24.04": ["Ubuntu 24.04", "noble"],
  "ubuntu-22.04": ["Ubuntu 22.04", "jammy"],
};
const DEBIAN = ["debian-13", "debian-12"];
const UBUNTU = ["ubuntu-26.04", "ubuntu-24.04", "ubuntu-22.04"];

/** apt releases: `{os}` and `{codename}` in the URL and suite are the distribution's. */
const apt = (ids: string[], url: string, suite: string): TemplateRelease[] =>
  ids.map((id) => {
    const [name, codename] = CODENAMES[id]!;
    const fill = (text: string) => text.replace("{os}", id.split("-")[0]!).replace("{codename}", codename);
    return { id, name, url: fill(url), suite: fill(suite), releasever: "" };
  });

const el = (url: string): TemplateRelease[] =>
  ["10", "9"].map((v) => ({
    id: `el-${v}`, name: `RHEL ${v}, Rocky Linux ${v}, AlmaLinux ${v}`, url, suite: "", releasever: v,
  }));

type Common = Pick<RepositoryTemplate, "vendor" | "product" | "about" | "docs">;

const template = (
  common: Common, key: string, on: string, releases: TemplateRelease[], components: string[], key_url: string, fingerprint: string,
): RepositoryTemplate => ({
  ...common, key,
  name: { en: `${common.product.en} for ${on}`, fr: `${common.product.fr} pour ${on.replace(" and derivatives", " et dérivées").replace(" and ", " et ")}` },
  family: releases[0]!.suite ? "apt" : "dnf", url: releases[0]!.url, suites: [...new Set(releases.map((r) => r.suite).filter(Boolean))],
  components, architectures: [], releases, key_url, fingerprint, fingerprint_published: true, credentials: false, note: null,
});

const same = (name: string) => ({ en: name, fr: name });
const DOCKER: Common = {
  vendor: "Docker", product: same("Docker CE"), docs: "https://docs.docker.com/engine/install/",
  about: { en: "Containers: Docker Engine, its command line and Compose", fr: "Conteneurs : le moteur Docker, sa ligne de commande et Compose" },
};
const GITLAB: Common = {
  vendor: "GitLab", product: same("GitLab CE"), docs: "https://docs.gitlab.com/install/package/",
  about: { en: "Code hosting and CI/CD, Community Edition", fr: "Hébergement de code et CI/CD, édition Community" },
};
const POSTGRESQL: Common = {
  vendor: "PostgreSQL", product: same("PostgreSQL"), docs: "https://wiki.postgresql.org/wiki/Apt",
  about: { en: "PostgreSQL database, every supported version", fr: "Base de données PostgreSQL, toutes les versions prises en charge" },
};
const GRAFANA: Common = {
  vendor: "Grafana Labs", product: same("Grafana"), docs: "https://grafana.com/docs/grafana/latest/setup-grafana/installation/",
  about: { en: "Dashboards and graphs", fr: "Tableaux de bord et graphiques" },
};

export const TEMPLATES: RepositoryTemplate[] = [
  template(DOCKER, "docker-ce-debian", "Debian", apt(DEBIAN, "https://download.docker.com/linux/debian", "{codename}"), ["stable"],
    "https://download.docker.com/linux/debian/gpg", "9DC858229FC7DD38854AE2D88D81803C0EBFCD88"),
  template(DOCKER, "docker-ce-ubuntu", "Ubuntu", apt(UBUNTU, "https://download.docker.com/linux/ubuntu", "{codename}"), ["stable"],
    "https://download.docker.com/linux/ubuntu/gpg", "9DC858229FC7DD38854AE2D88D81803C0EBFCD88"),
  template(DOCKER, "docker-ce-rhel", "RHEL", el("https://download.docker.com/linux/rhel/$releasever/$basearch/stable"), [],
    "https://download.docker.com/linux/rhel/gpg", "060A61C51B558A7F742B77AAC52FEB6B621E9F35"),
  template(GITLAB, "gitlab-ce-apt", "Debian and Ubuntu", apt([...DEBIAN, ...UBUNTU], "https://packages.gitlab.com/gitlab/gitlab-ce/{os}/{codename}", "{codename}"), ["main"],
    "https://packages.gitlab.com/gpgkey/gpg.key", "F6403F6544A38863DAA0B6E03F01618A51312F3F"),
  template(GITLAB, "gitlab-ce-rpm", "RHEL and derivatives", el("https://packages.gitlab.com/gitlab/gitlab-ce/el/$releasever/$basearch"), [],
    "https://packages.gitlab.com/gpgkey/gitlab/CB947AD886C8E8FD.pub.gpg", "98BFDB87FCF10076416C1E0BAD997ACC82DD593D"),
  template(POSTGRESQL, "postgresql-pgdg-apt", "Debian and Ubuntu", apt([...DEBIAN, ...UBUNTU], "https://apt.postgresql.org/pub/repos/apt", "{codename}-pgdg"), ["main"],
    "https://www.postgresql.org/media/keys/ACCC4CF8.asc", "B97B0AFCAA1A47F044F244A07FCC7D46ACCC4CF8"),
  template(GRAFANA, "grafana-apt", "Debian and Ubuntu", apt([...DEBIAN, ...UBUNTU], "https://apt.grafana.com", "stable"), ["main"],
    "https://apt.grafana.com/gpg.key", "B53AE77BADB630A683046005963FA27710458545"),
  template(GRAFANA, "grafana-rpm", "RHEL and derivatives", el("https://rpm.grafana.com"), [],
    "https://rpm.grafana.com/gpg.key", "B53AE77BADB630A683046005963FA27710458545"),
];

const uid: Record<string, string> = {
  "9DC858229FC7DD38854AE2D88D81803C0EBFCD88": "Docker Release (CE deb) <docker@docker.com>",
  "060A61C51B558A7F742B77AAC52FEB6B621E9F35": "Docker Release (CE rpm) <docker@docker.com>",
  "F6403F6544A38863DAA0B6E03F01618A51312F3F": "GitLab B.V. (package repository signing key) <packages@gitlab.com>",
  "98BFDB87FCF10076416C1E0BAD997ACC82DD593D": "GitLab, Inc. <support@gitlab.com>",
  "B97B0AFCAA1A47F044F244A07FCC7D46ACCC4CF8": "PostgreSQL Debian Repository",
  "B53AE77BADB630A683046005963FA27710458545": "Grafana Labs <engineering@grafana.com>",
};

/** A key as the central server would read it; its armored text is made up. */
export function readKey(lookup: RepositoryKeyLookup): RepositoryKey {
  const found = "template" in lookup ? TEMPLATES.find((t) => t.key === lookup.template) : undefined;
  const fingerprint = found?.fingerprint ?? "0123456789ABCDEF0123456789ABCDEF01234567";
  return {
    fingerprint, user_ids: [uid[fingerprint] ?? "Example packages <packages@example.com>"],
    armored: "-----BEGIN PGP PUBLIC KEY BLOCK-----\n\nZGVtbw==\n-----END PGP PUBLIC KEY BLOCK-----\n",
  };
}

function repository(n: number, name: string, key: string, release: string, mirrorName?: string): Repository {
  const from = TEMPLATES.find((t) => t.key === key)!;
  const { url, suite } = from.releases.find((r) => r.id === release)!;
  const mirror = MIRRORS.find((m) => m.name === mirrorName);
  return {
    id: demoId(60, n), customer_id: mirror ? null : CUSTOMER.id, name, slug: name.toLowerCase().replace(/[^a-z0-9]+/g, "-"),
    delivery: mirror ? "mirror" : "direct", family: from.family, url, suite, components: from.components, architectures: [],
    key: readKey({ template: key }), credentials: false, template: key, mirror_id: mirror?.id ?? null,
    created_at: ago(40 * DAY), updated_at: ago(40 * DAY),
  };
}

export const REPOSITORIES: Repository[] = [
  repository(1, "Docker CE, Debian 12", "docker-ce-debian", "debian-12", "docker-ce-debian-12"),
  repository(2, "GitLab CE, Ubuntu 24.04", "gitlab-ce-apt", "ubuntu-24.04"),
  {
    ...repository(3, "Internal tools", "docker-ce-debian", "debian-12"),
    url: "https://packages.example.com/debian", components: ["main"], key: readKey({ url: "https://packages.example.com/key.asc" }),
    credentials: true, template: null,
  },
  repository(4, "Docker CE, Ubuntu 24.04", "docker-ce-ubuntu", "ubuntu-24.04"),
  repository(5, "Docker CE, RHEL", "docker-ce-rhel", "el-9"),
  repository(6, "PostgreSQL, Debian 12", "postgresql-pgdg-apt", "debian-12"),
  repository(7, "Grafana", "grafana-apt", "debian-12"),
];
