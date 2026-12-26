import type { Repository, RepositoryTemplate, TemplateRelease } from "@/lib/api";

export const DOCKER_KEY = "9DC858229FC7DD38854AE2D88D81803C0EBFCD88";

export function repository(overrides: Partial<Repository> = {}): Repository {
  return {
    id: "5b0c6a34-7d1e-4f29-8a63-c2d4e6f80a11",
    customer_id: "c1",
    name: "Docker CE, Debian 13",
    slug: "docker-ce-debian-13",
    delivery: "direct",
    family: "apt",
    url: "https://download.docker.com/linux/debian",
    suite: "trixie",
    components: ["stable"],
    architectures: [],
    key: { fingerprint: DOCKER_KEY, user_ids: ["Docker Release (CE deb) <docker@docker.com>"], armored: "KEY" },
    credentials: false,
    template: "docker-ce-debian",
    mirror_id: null,
    created_at: "2026-12-01T10:00:00Z",
    updated_at: "2026-12-01T10:00:00Z",
    ...overrides,
  };
}

const both = (text: string) => ({ en: text, fr: text });

function release(id: string, name: string, url: string, suite: string, releasever = ""): TemplateRelease {
  return { id, name, url, suite, releasever };
}

export function template(overrides: Partial<RepositoryTemplate> = {}): RepositoryTemplate {
  const url = "https://download.docker.com/linux/debian";
  return {
    key: "docker-ce-debian",
    vendor: "Docker",
    product: both("Docker CE"),
    about: { en: "Containers", fr: "Conteneurs" },
    name: { en: "Docker CE for Debian", fr: "Docker CE pour Debian" },
    docs: "https://docs.docker.com/engine/install/debian/",
    family: "apt",
    url,
    suites: ["trixie", "bookworm"],
    components: ["stable"],
    architectures: [],
    releases: [release("debian-13", "Debian 13", url, "trixie"), release("debian-12", "Debian 12", url, "bookworm")],
    key_url: "https://download.docker.com/linux/debian/gpg",
    fingerprint: DOCKER_KEY,
    fingerprint_published: true,
    credentials: false,
    note: null,
    ...overrides,
  };
}

const RHEL = "https://download.docker.com/linux/rhel/$releasever/$basearch/stable";

export const dockerRhel = template({
  key: "docker-ce-rhel",
  name: { en: "Docker CE for RHEL", fr: "Docker CE pour RHEL" },
  family: "dnf",
  url: RHEL,
  suites: [],
  components: [],
  releases: [release("rhel-10", "RHEL 10", RHEL, "", "10"), release("rhel-9", "RHEL 9", RHEL, "", "9")],
});

/** One version of a product that has several for the same distribution. */
export const postgres = (version: string) => {
  const url = `https://download.postgresql.org/pub/repos/yum/${version}/redhat/rhel-$releasever_major.$releasever_minor-$basearch`;
  return template({
    key: `postgresql-${version}`,
    vendor: "PostgreSQL",
    product: both("PostgreSQL"),
    name: { en: `PostgreSQL ${version} for RHEL`, fr: `PostgreSQL ${version} pour RHEL` },
    family: "dnf",
    url,
    suites: [],
    components: [],
    releases: [release("el-9", "RHEL 9, Rocky Linux 9", url, "", "9")],
  });
};
