#!/usr/bin/env python3
"""Checks the repository templates (ADR-0238) against the real repositories.

    scripts/check-repository-templates.py [template key or part of one...]

For each distribution a template serves, in a container of it without any
privilege: downloads the vendor's key, keeps the one with the template's
fingerprint, then lets apt read the repository with that key alone, or dnf
list it and rpm check the signature of a package's header. Needs docker and
gpg, and the Internet. Run it when adding a template, and when a vendor
changes its key: vendors do.
"""
import base64, collections, pathlib, re, subprocess, sys, tempfile, tomllib, urllib.request

ROOT = pathlib.Path(__file__).resolve().parent.parent / "crates/server/src/repositories"
IMAGES = {
    "debian-13": "debian:13", "debian-12": "debian:12",
    "ubuntu-26.04": "ubuntu:26.04", "ubuntu-24.04": "ubuntu:24.04", "ubuntu-22.04": "ubuntu:22.04",
    "el-10": "almalinux:10", "el-9": "almalinux:9", "alma-10": "almalinux:10", "alma-9": "almalinux:9",
    "rhel-10": "redhat/ubi10", "rhel-9": "redhat/ubi9",
    "rocky-10": "rockylinux/rockylinux:10", "rocky-9": "rockylinux/rockylinux:9",
    "centos-10": "quay.io/centos/centos:stream10", "centos-9": "quay.io/centos/centos:stream9",
}  # fmt: skip
# apt fails on a signature its policy refuses; the count shows the suite is not empty.
APT = """
export DEBIAN_FRONTEND=noninteractive
(apt-get update && apt-get install -y ca-certificates) >/tmp/setup 2>&1 || { cat /tmp/setup; exit 1; }
rm -rf /etc/apt/sources.list /etc/apt/sources.list.d/*
for dir in /work/*/; do
  rm -rf /var/lib/apt/lists/* /etc/apt/sources.list.d/*
  cp "$dir/source" /etc/apt/sources.list.d/x.sources; cp "$dir/key" /etc/apt/x.asc
  if out=$(apt-get update -o APT::Update::Error-Mode=any 2>&1); then
    n=$(apt-cache dumpavail | grep -c '^Package:')
    [ "$n" -gt 0 ] && echo "RESULT $(basename "$dir") ok $n packages" || echo "RESULT $(basename "$dir") FAILED no package"
  else echo "RESULT $(basename "$dir") FAILED $(echo "$out" | grep -E '^(E|W|Err)' | tr '\\n' ' ')"; fi
done
"""
# The first MiB of a package holds its header: rpm checks that signature without the payload.
DNF = """
rm -f /etc/yum.repos.d/*
for dir in /work/*/; do
  name=$(basename "$dir"); cp "$dir/source" /etc/yum.repos.d/x.repo; cp "$dir/key" /etc/x.asc
  rm -rf /tmp/db /tmp/p.rpm; mkdir /tmp/db; rpmkeys --dbpath /tmp/db --import /etc/x.asc 2>/tmp/import
  url=$(dnf -q repoquery --latest-limit 1 --location --arch "$(uname -m),noarch" 2>/tmp/err | grep '^http' | tail -1)
  [ -n "$url" ] || { echo "RESULT $name FAILED $(tr '\\n' ' ' </tmp/err)"; continue; }
  curl -sSL -r 0-33554431 -o /tmp/p.rpm "$url"
  out=$(rpm --dbpath /tmp/db -qp --qf '%{NAME} %|RSAHEADER?{%{RSAHEADER:pgpsig}}:{%{DSAHEADER:pgpsig}}|\\n' /tmp/p.rpm 2>&1)
  case "$out" in
    *NOKEY*|*BAD*|*rror*|*"(none)"*|"") echo "RESULT $name FAILED $(cat /tmp/import) $out" ;;
    *) echo "RESULT $name ok $out" ;;
  esac
done
"""


def key(url, fingerprint):
    """The vendor's key with `fingerprint`, armored; None when the file does not hold it."""
    request = urllib.request.Request(url, headers={"User-Agent": "MonitorFlow"})
    data = urllib.request.urlopen(request, timeout=60).read()
    with tempfile.TemporaryDirectory() as home:
        gpg = ["gpg", "--homedir", home, "--batch", "--quiet"]
        subprocess.run([*gpg, "--import"], input=data, check=True, capture_output=True)
        return subprocess.run([*gpg, "--armor", "--export", fingerprint], check=True, capture_output=True).stdout


def templates():
    codenames = dict(re.findall(r'^    \("([a-z]+-[\d.]+)", "[^"]+", "([^"]+)"\)', (ROOT / "templates.rs").read_text(), re.M))
    for path in sorted((ROOT / "templates").glob("*.toml")):
        for t in tomllib.loads(path.read_text())["template"]:
            for on in t["on"]:
                system, version = on.split("-", 1)
                fill = {"{os}": system, "{version}": version, "{codename}": codenames[on]}
                url, suite = t["url"], t.get("suite", "")
                for name, value in fill.items():
                    url, suite = url.replace(name, value), suite.replace(name, value)
                yield t, on, url, suite


def main():
    wanted, failed, jobs, keys = sys.argv[1:], [], collections.defaultdict(list), {}
    for t, on, url, suite in templates():
        if wanted and not any(w in t["key"] for w in wanted):
            continue
        if t.get("credentials"):
            print(f"{on:13} {t['key']}: skipped, needs a login")
            continue
        if t["key"] not in keys:
            try:
                keys[t["key"]] = key(t["key_url"], t["fingerprint"])
            except Exception as error:
                keys[t["key"]] = None
                print(f"{t['key']}: FAILED {error}")
        if not keys[t["key"]]:
            failed.append(f"{t['key']}: {t['key_url']} does not hold {t['fingerprint']}")
            continue
        if t["family"] == "apt":
            source = f"Types: deb\nURIs: {url}\nSuites: {suite}\nSigned-By: /etc/apt/x.asc\n"
            source += f"Components: {' '.join(t['components'])}\n" if t.get("components") else ""
        else:
            source = f"[x]\nname=x\nbaseurl={url}\nenabled=1\ngpgcheck=1\ngpgkey=file:///etc/x.asc\n"
        jobs[on].append((t["key"], source, keys[t["key"]]))
    for on, items in jobs.items():
        setup = "".join(
            f"mkdir -p /work/{name}; echo {base64.b64encode(source.encode()).decode()} | base64 -d >/work/{name}/source;"
            f" echo {base64.b64encode(armored).decode()} | base64 -d >/work/{name}/key\n"
            for name, source, armored in items
        )
        script = setup + (APT if on.startswith(("debian", "ubuntu")) else DNF)
        run = subprocess.run(["docker", "run", "--rm", "-i", IMAGES[on], "bash", "-s"], input=script, text=True, capture_output=True)
        results = dict(re.findall(r"^RESULT (\S+) (.*)$", run.stdout, re.M))
        for name, _, _ in items:
            result = results.get(name, "FAILED " + (run.stderr or run.stdout)[-300:])
            print(f"{on:13} {name}: {result}", flush=True)
            if not result.startswith("ok"):
                failed.append(f"{name} on {on}")
    print("\n".join(["", "Not verified:", *failed]) if failed else "\nEvery template is verified.")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
