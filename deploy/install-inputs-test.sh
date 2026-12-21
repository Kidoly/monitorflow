#!/bin/sh
# Unit tests of deploy/install.sh and deploy/install-server.sh that need no
# root, network or container: the checks of their settings, and that a copy
# cut short, as a `curl | sh` that loses its connection gives it, runs
# nothing. The end-to-end tests (install-test.sh, install-server-test.sh)
# cover the rest.
#   deploy/install-inputs-test.sh
set -eu

here=$(cd "$(dirname "$0")" && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
shell=$(command -v sh)
failed=0

# A PATH where `id` says a user that is not root: an installer that runs at
# all stops at its first check, whoever runs this test.
mkdir "$tmp/bin"
printf '#!%s\necho 1000\n' "$shell" >"$tmp/bin/id"
chmod 0755 "$tmp/bin/id"

result() {
    if [ "$1" = "$2" ]; then
        printf 'ok    %s\n' "$3"
    else
        printf 'FAIL  %s (expected %s)\n' "$3" "$2"
        sed 's/^/      /' "$tmp/out"
        failed=1
    fi
}

# The functions of installer $1: everything before main, which only sets
# variables and defines functions.
functions() {
    grep -q '^main() {$' "$here/$1" || {
        echo "FAIL  $1 has no main function: a download cut short would run part of it" >&2
        exit 1
    }
    sed '/^main() {$/,$d' "$here/$1" >"$tmp/$1"
}
functions install.sh
functions install-server.sh

# expect pass|fail INSTALLER NAME SCRIPT: runs SCRIPT with the functions of
# INSTALLER in a subshell, where `die` exits. The checks need no program.
expect() {
    if (
        PATH=$tmp/bin
        # shellcheck disable=SC1090
        . "$tmp/$2"
        eval "$4"
    ) >"$tmp/out" 2>&1; then got=pass; else got=fail; fi
    result "$got" "$1" "$2: $3"
}

# install.sh writes MF_SERVER and MF_ENROLL into relay.toml.
expect pass install.sh "host:port" 'to_url monitorflow.example.com:7443 MF_SERVER 7443'
expect pass install.sh "IPv6 in brackets" 'to_url "[2001:db8::1]:7443" MF_SERVER 7443'
expect pass install.sh "https URL" 'to_url https://relay1.example.com:7443 MF_SERVER 7443'
expect fail install.sh "https URL with a quote" 'to_url "https://relay1.example.com\"x" MF_SERVER 7443'
expect fail install.sh "https URL with a new line" "to_url 'https://relay1.example.com
enroll_url = \"x\"' MF_SERVER 7443"
expect fail install.sh "https URL with a space" 'to_url "https://relay1 x" MF_SERVER 7443'
expect fail install.sh "empty https URL" 'to_url https:// MF_SERVER 7443'
expect fail install.sh "http URL" 'to_url http://relay1.example.com:7443 MF_SERVER 7443'

# MF_REQUIRE_SIGNATURE=1 holds even when the installer has no key at all.
expect fail install.sh "no release key with MF_REQUIRE_SIGNATURE=1" 'MF_REQUIRE_SIGNATURE=1; verify_signature'
expect pass install.sh "no release key without MF_REQUIRE_SIGNATURE" 'MF_REQUIRE_SIGNATURE=; verify_signature'

expect pass install.sh "flag unset" 'MF_ALLOW_SCRIPTS=; check_flag MF_ALLOW_SCRIPTS'
expect pass install.sh "flag 0 on an agent" 'MF_ALLOW_SCRIPTS=0; check_flag MF_ALLOW_SCRIPTS'
expect fail install.sh "flag 2" 'MF_ALLOW_SCRIPTS=2; check_flag MF_ALLOW_SCRIPTS'
expect fail install.sh "agent flag on a relay" 'MF_ROLE=relay; MF_REMOTE_TERMINAL=1; check_flag MF_REMOTE_TERMINAL'

# The consent of each tool of the server's page (ADR-0241).
for value in "" 0 off read change; do
    expect pass install.sh "tool consent '$value'" "MF_ROLE=agent; MF_REMOTE_PROCESSES=$value; check_tool MF_REMOTE_PROCESSES"
done
expect fail install.sh "tool consent 1" 'MF_ROLE=agent; MF_REMOTE_SERVICES=1; check_tool MF_REMOTE_SERVICES'
expect fail install.sh "tool consent on" 'MF_ROLE=agent; MF_REMOTE_SERVICES=on; check_tool MF_REMOTE_SERVICES'
expect fail install.sh "tool consent on a relay" 'MF_ROLE=relay; MF_REMOTE_PROCESSES=read; check_tool MF_REMOTE_PROCESSES'

# shellcheck disable=SC2016 # expanded by expect, with the installer's functions
for installer in install.sh install-server.sh; do
    expect pass $installer "latest release" 'MF_VERSION=; MF_DOWNLOAD_URL=; release_base; [ "$base" = "$RELEASES/latest/download" ]'
    expect pass $installer "release by version" 'MF_VERSION=v0.13.0; MF_DOWNLOAD_URL=; release_base; [ "$base" = "$RELEASES/download/v0.13.0" ]'
    expect pass $installer "own download URL" 'MF_VERSION=; MF_DOWNLOAD_URL=https://monitor.example.com:8443/agent/0.13.0/; release_base; [ "$base" = https://monitor.example.com:8443/agent/0.13.0 ]'
    expect fail $installer "version with a slash" 'MF_VERSION=../x; MF_DOWNLOAD_URL=; release_base'
    expect fail $installer "http download URL" 'MF_VERSION=; MF_DOWNLOAD_URL=http://monitor.example.com/agent; release_base'
    expect fail $installer "download URL with a new line" "MF_VERSION=; MF_DOWNLOAD_URL='https://monitor.example.com/agent
SERVER_IMAGE=x'; release_base"
    expect fail $installer "download URL with a dollar sign" "MF_VERSION=; MF_DOWNLOAD_URL='https://monitor.example.com/\${HOME}'; release_base"
done

# install-server.sh writes MF_SHARE_ADDRESS into .env and the join file.
expect pass install-server.sh "IPv4 share address" 'valid_address 192.0.2.10'
expect pass install-server.sh "IPv6 share address" 'valid_address "[2001:db8::10]"'
expect fail install-server.sh "share address with a new line" "valid_address '192.0.2.10
SERVER_IMAGE=x'"
expect fail install-server.sh "share address that is a name" 'valid_address monitor.example.com'
expect fail install-server.sh "empty share address" 'valid_address ""'

# install-server.sh offers to sign in to a Claude subscription only when a
# terminal can answer, does it only on yes, and goes on whatever happens.
# Builtins only: PATH has no other program.
# shellcheck disable=SC2016 # expanded by eval, in the test's subshell
claude='ask() { printf %s "$reply"; }; claude_login() { echo called >"$tmp/claude"; return "$code"; }; : >"$tmp/claude"; code=0'
expect pass install-server.sh "no Claude question without a terminal" \
    "$claude; has_tty() { return 1; }; reply=y; offer_claude && [ ! -s \"\$tmp/claude\" ]"
expect pass install-server.sh "no Claude sign-in by default" \
    "$claude; has_tty() { return 0; }; reply=; offer_claude && [ ! -s \"\$tmp/claude\" ]"
expect pass install-server.sh "Claude sign-in on yes" \
    "$claude; has_tty() { return 0; }; reply=y; out=\$(offer_claude) && [ -s \"\$tmp/claude\" ] && case \$out in *warning:*) exit 1 ;; esac"
expect pass install-server.sh "a failed Claude sign-in only warns" \
    "$claude; has_tty() { return 0; }; reply=y; code=1; out=\$(offer_claude) && case \$out in *'warning:'*claude-login*) ;; *) exit 1 ;; esac"

# A whole installer runs main, which stops at once without root; one cut in
# the middle of main is a syntax error and runs nothing.
for installer in install.sh install-server.sh; do
    PATH=$tmp/bin "$shell" "$here/$installer" >"$tmp/out" 2>&1 || true
    if grep -q 'run as root' "$tmp/out"; then got=pass; else got=fail; fi
    result $got pass "$installer: a whole copy runs"
    start=$(grep -b '^main() {$' "$here/$installer" | cut -d : -f 1)
    size=$(wc -c <"$here/$installer")
    head -c $(((start + size) / 2)) "$here/$installer" >"$tmp/cut.sh"
    PATH=$tmp/bin "$shell" "$tmp/cut.sh" >"$tmp/out" 2>&1 || true
    if grep -q 'monitorflow:' "$tmp/out"; then got=fail; else got=pass; fi
    result $got pass "$installer: a copy cut short runs nothing"
done

[ "$failed" = 0 ] || exit 1
echo "all installer checks passed"
