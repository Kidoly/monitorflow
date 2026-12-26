import { afterEach, describe, expect, it } from "vitest";

import { setActiveLocale } from "@/i18n/locale";
import { dockerRhel, postgres, repository, template } from "@/test/repositories";

import {
  alsoServes,
  defaultName,
  fingerprintText,
  mirrorProblem,
  parseAptLine,
  productsOf,
  releasesOf,
  sourceOf,
  sourceText,
  templatesFor,
  versionName,
} from "./repositories";

const docker = productsOf([dockerRhel, template()])[0]!;
const [debian] = template().releases;
const [rhel10] = dockerRhel.releases;

describe("repositories", () => {
  afterEach(() => setActiveLocale("en"));

  it("gathers a vendor's templates under what a person looks for", () => {
    const products = productsOf([postgres("18"), dockerRhel, template(), postgres("17")]);
    expect(products.map((p) => [p.id, p.templates.length])).toEqual([["docker-ce", 2], ["postgresql", 2]]);
    expect(releasesOf(docker).map((r) => r.name)).toEqual(["Debian 13", "Debian 12", "RHEL 10", "RHEL 9"]);
    expect(templatesFor(products[1]!, "el-9").map((t) => t.key)).toEqual(["postgresql-18", "postgresql-17"]);
  });

  it("names a repository after what it serves", () => {
    expect(defaultName(docker, template(), debian!, "direct")).toBe("Docker CE, Debian 13");
    // dnf fills the release by itself: one direct repository serves them all.
    expect(alsoServes(dockerRhel, rhel10!).map((r) => r.name)).toEqual(["RHEL 9"]);
    expect(defaultName(docker, dockerRhel, rhel10!, "direct")).toBe("Docker CE for RHEL");
    expect(defaultName(docker, dockerRhel, rhel10!, "mirror")).toBe("Docker CE, RHEL 10");
    const pg = productsOf([postgres("18"), postgres("17")])[0]!;
    expect(defaultName(pg, pg.templates[0]!, pg.templates[0]!.releases[0]!, "mirror")).toBe("PostgreSQL 18, RHEL 9");
    expect(versionName(template())).toBe("Docker CE");
    expect(versionName(template({ name: { en: "Ceph Squid for Proxmox VE 9, Enterprise", fr: "" } }))).toBe(
      "Ceph Squid for Proxmox VE 9, Enterprise",
    );
    setActiveLocale("fr");
    expect(defaultName(docker, dockerRhel, rhel10!, "direct")).toBe("Docker CE pour RHEL");
  });

  it("names the release and architecture in the URL a mirror copies", () => {
    expect(sourceOf(dockerRhel, rhel10!, "direct", "x86_64").url).toBe(rhel10!.url);
    const mirrored = sourceOf(dockerRhel, rhel10!, "mirror", "aarch64");
    expect(mirrored.url).toBe("https://download.docker.com/linux/rhel/10/aarch64/stable");
    const pg = postgres("18");
    expect(sourceOf(pg, pg.releases[0]!, "mirror", "x86_64").url).toMatch(/\/18\/redhat\/rhel-9-x86_64$/);
    expect(mirrorProblem(mirrored)).toBeNull();
    expect(mirrorProblem({ url: rhel10!.url, suite: "" })).toBe("variables");
    expect(mirrorProblem({ url: "https://pkgs.k8s.io/deb", suite: "./" })).toBe("flat");
  });

  it("reads a vendor's deb line", () => {
    expect(
      parseAptLine("deb [arch=amd64,arm64 signed-by=/etc/apt/keyrings/a.asc] https://packages.example.com/debian trixie main extra"),
    ).toEqual({ url: "https://packages.example.com/debian", suite: "trixie", components: ["main", "extra"], architectures: ["amd64", "arm64"] });
    expect(parseAptLine("deb https://packages.example.com/deb ./")).toEqual({
      url: "https://packages.example.com/deb", suite: "./", components: [], architectures: [],
    });
    expect(parseAptLine("https://packages.example.com/debian")).toBeNull();
  });

  it("writes sources and fingerprints for a person", () => {
    expect(sourceText(repository())).toBe("download.docker.com/linux/debian · trixie · stable");
    expect(fingerprintText("9DC858229FC7")).toBe("9DC8 5822 9FC7");
  });
});
