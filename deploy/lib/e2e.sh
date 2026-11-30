# Helpers shared by the end-to-end tests of deploy/*-test/run-e2e.sh,
# which source this file. A script that needs another version of one
# defines it after the source line. The API helpers read $API, $JAR and
# $PASSWORD, and ip_of $NET and $P, when they are called.
# shellcheck shell=bash disable=SC2154

fail() { echo "FAIL: $*" >&2; exit 1; }
ok() { echo "ok: $*"; }
step() { echo; echo "== $*"; }

# Fails unless the working directory $1 is this user's own and not a
# link, then makes it private. Under a shared /tmp another user could
# have made it first, to read or replace the keys, passwords and binaries
# a test puts there.
own_dir() {
    [[ -d "$1" && ! -L "$1" && -O "$1" ]] || fail "$1 is not this user's own directory: remove it, or set MF_E2E_DIR"
    chmod 700 "$1"
}

# Signs in as admin, keeping the session in $JAR.
sign_in() {
    curl -sf -c "$JAR" -o /dev/null -H 'Content-Type: application/json' -H 'X-MonitorFlow-CSRF: 1' \
        -d "{\"username\":\"admin\",\"password\":\"$PASSWORD\"}" "$API/api/auth/login" || fail "sign-in"
}

get() { curl -sf -b "$JAR" "$API$1"; }
# METHOD PATH BODY: the body, then the status on a line of its own. The
# body goes on stdin: an export does not fit on a command line.
send() { printf '%s' "$3" | curl -s -b "$JAR" -X "$1" -H 'Content-Type: application/json' -H 'X-MonitorFlow-CSRF: 1' --data-binary @- -w '\n%{http_code}' "$API$2"; }
# Reads what send printed: the body when the status is $1, else fails.
expect() {
    local out status
    out=$(cat); status=${out##*$'\n'}
    [[ "$status" == "$1" ]] || { echo "${out%$'\n'*}" >&2; fail "expected HTTP $1, got $status"; }
    echo "${out%$'\n'*}"
}

# SECONDS COMMAND...: runs the command once a second until it succeeds.
until_ok() {
    local seconds=$1; shift
    for _ in $(seq "$seconds"); do "$@" >/dev/null 2>&1 && return 0; sleep 1; done
    return 1
}

# The address of the container $P-$1 on the network $NET.
ip_of() { docker inspect -f "{{(index .NetworkSettings.Networks \"$NET\").IPAddress}}" "$P-$1"; }
