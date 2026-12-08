#!/usr/bin/env bash
# End-to-end test of server updates (ADR-0056): starts the production
# compose from a copy of deploy/ with a base version of the images, pushes
# a newer "release" to a local registry and serves its signed release
# files, then updates through the API as the web interface does: check,
# update. Checks that the new version runs, the data is kept, the backup
# exists, the agent release is cached and the updater replaced itself.
# The deployment starts on a compose file without TLS to the metric and
# log stores, as an older release had, and the new updater moves it to
# its own by itself, data kept (ADR-0087).
# It starts on PostgreSQL 17, with its data at the root of the `pgdata`
# volume as compose files before ADR-0196 kept it: the new updater moves
# the data to the PostgreSQL of this checkout's compose file, on a volume
# of its own, and keeps the previous volume.
# Then a release whose server image cannot start is rolled back, and a
# downgrade and a release signed by another key are refused. Then, a
# backup taken with "Back up now" is downloaded and restored with
# deploy/restore.sh (ADR-0058). Last, from PostgreSQL 17 again, a move
# whose restore fails is undone: PostgreSQL 17 runs on its data.
#
# The images must trust MF_TEST_SIGNING_KEY: build them with its public
# half in deploy/release-keys.pem. With MF_TEST_BUILD=0 the images are not
# built, and must exist: monitorflow-{server,web,updater}:e2e-base and
# monitorflow-{server,updater}:e2e-next, built with
# MONITORFLOW_BUILD_VERSION=99.0.0. Needs docker with compose (and buildx
# to build), curl, jq and openssl.
#   MF_TEST_SIGNING_KEY=key.pem deploy/update-test.sh
set -euo pipefail
repo=$(cd "$(dirname "$0")/.." && pwd)
key=$(realpath "${MF_TEST_SIGNING_KEY:?MF_TEST_SIGNING_KEY must name the release signing key the images trust}")
NEXT=99.0.0 BROKEN=99.1.0 UNTRUSTED=99.2.0
REGISTRY=localhost:${MF_TEST_REGISTRY_PORT:-5555}
HTTPS_PORT=38443
project=monitorflow-update
work=$(mktemp -d)

compose() {
    docker compose -p "$project" -f "$work/deploy/docker-compose.yml" -f "$work/deploy/docker-compose.test.yml" "$@"
}
cleanup() {
    compose down -v --remove-orphans >/dev/null 2>&1 || true
    # PostgreSQL's volumes of other major versions than the compose file's.
    docker volume ls -q --filter "label=com.docker.compose.project=$project" | xargs -r docker volume rm >/dev/null 2>&1 || true
    docker rm -f "$project-registry" >/dev/null 2>&1 || true
    # The updater wrote some files as root.
    rm -rf "$work" 2>/dev/null || docker run --rm -v "$work:/w" busybox:1.37 rm -rf /w/deploy /w/serve
    rm -rf "$work" 2>/dev/null || true
}
trap cleanup EXIT

failed=0
check() {
    printf '%-55s' "$1"
    shift
    if "$@" >/dev/null 2>&1; then echo ok; else echo FAILED; failed=1; fi
}

# Images: the base version, and the next one built as 99.0.0.
build() {
    docker buildx build --load --build-arg "MONITORFLOW_BUILD_VERSION=$2" \
        -f "$repo/deploy/docker/$1.Dockerfile" -t "$3" "$repo"
}
if [ "${MF_TEST_BUILD:-1}" != 0 ]; then
    for image in server web updater mirror; do build "$image" "" "monitorflow-$image:e2e-base"; done
    build server "$NEXT" monitorflow-server:e2e-next
    build updater "$NEXT" monitorflow-updater:e2e-next
fi
# A server image that never starts.
printf 'FROM monitorflow-server:e2e-next\nENTRYPOINT ["/bin/false"]\n' \
    | DOCKER_BUILDKIT=0 docker build -q -t monitorflow-server:e2e-broken - >/dev/null

docker run -d --name "$project-registry" -p "${REGISTRY#localhost:}:5000" registry:2.8.3 >/dev/null
for _ in $(seq 30); do curl -fs "http://$REGISTRY/v2/" >/dev/null && break; sleep 1; done
# Pushes a local image to the registry; prints it by digest.
push() {
    docker tag "$1" "$REGISTRY/$2:$3"
    docker push -q "$REGISTRY/$2:$3" >/dev/null
    docker image inspect --format '{{range .RepoDigests}}{{println .}}{{end}}' "$REGISTRY/$2:$3" \
        | grep -m1 "^$REGISTRY/$2@sha256:"
}
next_server=$(push monitorflow-server:e2e-next monitorflow-server "$NEXT")
next_web=$(push monitorflow-web:e2e-base monitorflow-web "$NEXT")
next_updater=$(push monitorflow-updater:e2e-next monitorflow-updater "$NEXT")
next_mirror=$(push monitorflow-mirror:e2e-base monitorflow-mirror "$NEXT")
broken_server=$(push monitorflow-server:e2e-broken monitorflow-server "$BROKEN")

# Signed release directories, as the release workflow makes them, with a
# stand-in agent binary for the agent cache.
release() { # version server-image signing-key
    local dir=$work/releases/$1
    mkdir -p "$dir"
    printf 'agent %s\n' "$1" >"$dir/monitorflow-agent-linux-x86_64"
    jq -n --arg v "$1" --arg s "$2" --arg w "$next_web" --arg u "$next_updater" --arg m "$next_mirror" \
        '{version: $v, images: {server: $s, web: $w, updater: $u, mirror: $m}}' >"$dir/images.json"
    local keys=$work/keys.pem
    { cat "$repo/deploy/release-keys.pem"; openssl pkey -in "$3" -pubout; } >"$keys"
    MF_SIGNING_KEY=$3 MF_RELEASE_KEYS=$keys MF_RELEASE_VERSION=$1 "$repo/deploy/release-files.sh" "$dir" >/dev/null
}
openssl genpkey -algorithm ed25519 -out "$work/other.pem" 2>/dev/null
mkdir -p "$work/serve"
release "$NEXT" "$next_server" "$key"
release "$BROKEN" "$broken_server" "$key"
release "$UNTRUSTED" "$next_server" "$work/other.pem"
# The release source serves one directory at a time, like a self-hosted copy.
serve() { find "$work/serve" -mindepth 1 -delete; cp "$work/releases/$1"/* "$work/serve/"; }

# PostgreSQL 17 as the compose files before ADR-0196 ran it, with its data
# at the root of the `pgdata` volume, in place of the PostgreSQL of this
# checkout, whose major version is NEW_PG.
PG17=postgres:17@sha256:ff87138949ad9a46f32ff23bd6852b52ce024a13dffe9b4087be98292cdd3b4f
NEW_PG=$(sed -n 's/^ *image: postgres:\([0-9]*\)@.*/\1/p' "$repo/deploy/docker-compose.yml")
pg17() {
    sed -e "s#image: postgres:[0-9]*@sha256:[0-9a-f]*#image: $PG17#" \
        -e 's#- pgdata-[0-9]*:/var/lib/postgresql$#- pgdata:/var/lib/postgresql/data#' \
        -e 's#^  pgdata-[0-9]*:$#  pgdata:#' "$@"
}

# The deployment: a copy of deploy/ with its .env, running the base images,
# and a plain HTTP file server as the release source.
cp -r "$repo/deploy" "$work/deploy"
rm -f "$work/deploy/.env"
# The compose file of a release before ADR-0087: plain HTTP to the stores.
# And before ADR-0109: the server on the role that owns the schema, which
# any client may use, and no password for a role of its own in .env.
# shellcheck disable=SC2016 # compose expands it
owner_url='"postgres://monitorflow:${POSTGRES_PASSWORD}@postgres:5432/monitorflow?sslmode=verify-full\&sslrootcert=/certs/ca.pem"'
sed -e '/^  storage-certs:$/,/^$/d' -e '/^    depends_on:$/{N;/storage-certs/d;}' -e '/^      - -tls/d' \
    -e '/^      - -httpAuth\./d' -e 's#https://victoria#http://victoria#' -e '/MONITORFLOW_STORAGE_TLS_DIR/d' \
    -e '/^  # One-shot, before every start of the server/,/^$/d' -e '/db-migrate: {/d' \
    -e '/MONITORFLOW_DATABASE_REQUIRE_RESTRICTED_ROLE/d' -e '/^    labels:$/{N;/pg-hba/d;}' \
    -e "s#MONITORFLOW_DATABASE_URL: \\*database-url#MONITORFLOW_DATABASE_URL: $owner_url#" \
    "$repo/deploy/docker-compose.yml" | pg17 >"$work/deploy/docker-compose.yml"
printf 'local    all  all                 trust\nhostssl  all  all  all            scram-sha-256\n' \
    >"$work/deploy/docker/pg_hba.conf"
cat >"$work/deploy/.env" <<EOF
DOMAIN=127.0.0.1
SERVER_NAMES=localhost
POSTGRES_PASSWORD=$(openssl rand -hex 16)
HTTPS_PORT=$HTTPS_PORT
HTTP_PORT=38080
GRPC_PORT=37443
ENROLL_PORT=37445
MIRROR_PORT=37480
RELEASE_URL=http://files:8080
SERVER_IMAGE=monitorflow-server:e2e-base
WEB_IMAGE=monitorflow-web:e2e-base
UPDATER_IMAGE=monitorflow-updater:e2e-base
MIRROR_IMAGE=monitorflow-mirror:e2e-base
EOF
cat >"$work/deploy/docker-compose.test.yml" <<EOF
services:
  files:
    image: busybox:1.37
    command: ["httpd", "-f", "-p", "8080", "-h", "/srv"]
    volumes: ["$work/serve:/srv:ro"]
    networks: [front, default]
  updater:
    environment:
      MONITORFLOW_UPDATE_TIMEOUT: "120"
EOF
compose up -d --no-build --wait --wait-timeout 600

password=$(openssl rand -hex 16)
compose exec -T server monitorflow-server user add --username admin --role admin <<<"$password" >/dev/null
compose exec -T server monitorflow-server token create --role agent --id ci-update --site kept --create-site >/dev/null
api="https://127.0.0.1:$HTTPS_PORT/api"
login() {
    curl -fsSk -c "$work/cookies" -H 'content-type: application/json' -H 'x-monitorflow-csrf: 1' \
        -d "$(jq -n --arg p "$password" '{username: "admin", password: $p}')" "$api/auth/login" >/dev/null
}
login
get() { curl -fsSk -b "$work/cookies" "$api/$1"; }
post() { curl -sSk -b "$work/cookies" -H 'content-type: application/json' -H 'x-monitorflow-csrf: 1' -o "$work/answer" -w '%{http_code}' -d "$2" "$api/$1"; }
psql() { compose exec -T postgres psql -U monitorflow -d monitorflow -tAc "$1"; }
# shellcheck source=deploy/db-role-test.sh
. "$repo/deploy/db-role-test.sh"
# The major version of the PostgreSQL that runs: 170007 is 17.
pg_major() { psql "SHOW server_version_num" | cut -c 1-2; }
check "the deployment starts on PostgreSQL 17" test "$(pg_major)" = 17
# Data PostgreSQL 17 wrote, read again on the new version: 5000 rows and
# their checksum.
psql "CREATE TABLE mf_moved AS SELECT g AS n, md5(g::text) AS h FROM generate_series(1, 5000) g" >/dev/null
moved_rows() { psql "SELECT count(*) || ' ' || md5(string_agg(h, '' ORDER BY n)) FROM mf_moved"; }
rows_on_17=$(moved_rows)

until_true() { # seconds command...
    local deadline=$((SECONDS + $1))
    shift
    until "$@" >/dev/null 2>&1; do
        [ "$SECONDS" -lt "$deadline" ] || return 1
        sleep 3
    done
}
updater_alive() { get server-update | jq -e '.updater.alive'; }
check "updater reports to the server" until_true 120 updater_alive

# Asks for an update as the web interface does; waits until it ends and
# prints its final state. Requests fail while the server restarts.
update() {
    serve "$1"
    post server-update/check '' >/dev/null
    jq -e --arg v "$1" '.latest.version == $v and .latest.newer' "$work/answer" >/dev/null \
        || { echo "check did not offer $1: $(cat "$work/answer")" >&2; return 1; }
    [ "$(post server-update "{\"version\": \"$1\"}")" = 202 ] \
        || { echo "update refused: $(cat "$work/answer")" >&2; return 1; }
    local id state deadline=$((SECONDS + 900))
    id=$(jq -r .id "$work/answer")
    while [ "$SECONDS" -lt "$deadline" ]; do
        sleep 5
        state=$(get server-update 2>/dev/null \
            | jq -r --arg id "$id" 'select(.update.id == $id and .update.finished_at != null) | .update.state' 2>/dev/null) || continue
        if [ -n "$state" ]; then echo "$state"; return 0; fi
    done
    echo timeout
}
server_version() { compose exec -T server monitorflow-server --version; }

# A sample written in plain HTTP, read back once the stores use TLS.
# shellcheck disable=SC2016 # expanded in the server container
compose exec -T server bash -c 'body="mf_update_kept 7 $(( $(date +%s) - 60 ))000"
    exec 3<>/dev/tcp/victoriametrics/8428
    printf "POST /api/v1/import/prometheus HTTP/1.0\r\nContent-Length: ${#body}\r\n\r\n%s" "$body" >&3
    head -n1 <&3' >/dev/null
compose exec -T server bash -c 'exec 3<>/dev/tcp/victoriametrics/8428 && printf "GET /internal/force_flush HTTP/1.0\r\n\r\n" >&3 && cat <&3' >/dev/null
# Without the files only a checkout has, the directory is what the
# installer makes. The base updater has looked at it already, at its start.
rm -f "$work/deploy/docker/"*.Dockerfile
pinned() { grep -qx "SERVER_IMAGE=$1" "$work/deploy/.env"; }

psql "SELECT bool_and(usename = 'monitorflow') FROM pg_stat_activity
      WHERE backend_type = 'client backend' AND client_addr IS NOT NULL" >"$work/owner-before"
chmod 600 "$work/deploy/.env"
echo "updating to $NEXT"
state=$(update "$NEXT") || state=error
get server-update | jq '.update' >"$work/next.json" || true
check "update to $NEXT succeeded" test "$state" = succeeded
# The new updater then puts the release's compose file in place and
# restarts what it changes: the checks below wait for it.
updater_replaced() { [ "$(docker inspect --format '{{.Config.Image}}' "$(compose ps -q updater)")" = "$next_updater" ]; }
check "the updater replaced itself" until_true 120 updater_replaced
same_compose() { cmp -s "$repo/deploy/docker-compose.yml" "$work/deploy/docker-compose.yml"; }
check "it put the release's compose file in place" until_true 300 same_compose
# The file is written before the stack restarts: until the updater notes
# the end of the switch, the old containers still run with plain HTTP.
compose_switched() { get server-update | jq -e '.update.steps | any(.message | test("compose file of this release (in place|did not work)"))'; }
check "the updater restarted the stack with it" until_true 300 compose_switched
compose_noted() { get server-update | jq -e '.update.steps | any(.message | test("compose file of this release in place"))'; }
check "the update page says so" compose_noted
# The move to the new PostgreSQL (ADR-0196).
check "PostgreSQL $NEW_PG runs" test "$(pg_major)" = "$NEW_PG"
check "with the rows PostgreSQL 17 wrote" test "$(moved_rows)" = "$rows_on_17"
check "on a volume of its own" docker volume inspect "${project}_pgdata-$NEW_PG"
check "PostgreSQL 17's volume is kept" docker volume inspect "${project}_pgdata"
move_reported() {
    get server-update | jq -e --argjson to "$NEW_PG" --arg kept "${project}_pgdata" \
        '.database | .state == "succeeded" and .from == 17 and .to == $to and .tables_checked > 0
            and .rows_checked >= 5000 and .previous_volume == $kept and .previous_kept_until != null'
}
check "the update page reports the move, table by table" move_reported
reports_version() { get server-update | jq -e --arg v "$NEW_PG." '.updater.running.database | startswith($v)'; }
check "and the version of PostgreSQL" until_true 120 reports_version
move_backup=$(get server-update | jq -r .database.backup)
check "the backup it loaded is listed" sh -c "curl -fsSk -b '$work/cookies' '$api/backups' | jq -e --arg b '$move_backup' '.files | map(.name) | index(\$b)'"
# The server's own database role (ADR-0109), on a server installed before it.
env_has() { grep -q "^$1=." "$work/deploy/.env"; }
check "the server ran on the owner role before" grep -qx t "$work/owner-before"
check ".env got a password for the server's role" env_has POSTGRES_APP_PASSWORD
check ".env stays private" test "$(stat -c %a "$work/deploy/.env")" = 600
runs_as_app() { [ "$(psql "$SERVER_RUNS_AS_APP")" = t ]; }
check "the server now runs on its own role" until_true 60 runs_as_app
check "which owns nothing and cannot change the audit log" test "$(psql "$APP_ROLE_RESTRICTED")" = t
hba_narrowed() { compose exec -T postgres grep -q monitorflow_app /etc/postgresql/pg_hba.conf; }
check "PostgreSQL reads the release's pg_hba.conf" hba_narrowed
stores_reached() { compose exec -T server monitorflow-server storage-check; }
check "the server reaches both stores over TLS" until_true 60 stores_reached
tls_flag() { docker inspect --format '{{json .Config.Cmd}}' "$(compose ps -q "$1")" | grep -q '"-tls"'; }
check "VictoriaMetrics runs with TLS" tls_flag victoriametrics
check "VictoriaLogs runs with TLS" tls_flag victorialogs
kept_sample() {
    # shellcheck disable=SC2016 # expanded in the server container
    compose exec -T server bash -c 'auth=$(printf "monitorflow:%s" "$(cat /var/lib/monitorflow/storage-tls/password)" | base64 -w0)
        printf "GET /api/v1/query?query=mf_update_kept HTTP/1.0\r\nHost: victoriametrics\r\nAuthorization: Basic %s\r\n\r\n" "$auth" \
        | openssl s_client -quiet -verify_return_error -CAfile /var/lib/monitorflow/server/ca/ca-cert.pem \
            -servername victoriametrics -connect victoriametrics:8428 2>/dev/null' | grep -q '"7"'
}
check "metrics written before the switch are kept" until_true 60 kept_sample
check "the server runs $NEXT" test "$(server_version)" = "monitorflow-server $NEXT"
check "the API reports $NEXT" sh -c "curl -fsSk -b '$work/cookies' '$api/server-update' | jq -e '.running_version == \"$NEXT\"'"
check ".env pins the release's images" pinned "$next_server"
check ".env pins the mirror image" grep -qx "MIRROR_IMAGE=$next_mirror" "$work/deploy/.env"
mirror_updated() { [ "$(docker inspect --format '{{.Config.Image}}' "$(compose ps -q mirror)")" = "$next_mirror" ]; }
check "the mirror tools run the release's image" mirror_updated
check "the session and the data are kept" test "$(psql "SELECT count(*) FROM sites WHERE name = 'kept'")" = 1
check "the update is audited" test "$(psql "SELECT count(*) FROM audit_log WHERE action = 'server.update'")" = 1
backup=$(jq -r .backup "$work/next.json")
check "a backup was taken before the update" grep -q '^monitorflow-backup-.*-update\.tar\.gz$' <<<"$backup"
get "backups/$backup" >"$work/update-backup.tar.gz" || true
check "it holds the database and the server's CA" \
    sh -c "tar -tzf '$work/update-backup.tar.gz' | grep -qx 'serverdata/ca/ca-key.pem' && tar -tzf '$work/update-backup.tar.gz' | grep -qx database.dump"
check "the backups page lists it" sh -c "curl -fsSk -b '$work/cookies' '$api/backups' | jq -e --arg b '$backup' '.files | map(.name) | index(\$b)'"
check "the agent release is cached" sh -c "docker compose -p $project -f '$work/deploy/docker-compose.yml' -f '$work/deploy/docker-compose.test.yml' exec -T server monitorflow-server agent-release list | grep -qx $NEXT"
check "the release's installer is served for installs" \
    curl -fsSk -o /dev/null "https://127.0.0.1:$HTTPS_PORT/agent/$NEXT/install.sh"
check "the new updater reports $NEXT" until_true 120 sh -c "curl -fsSk -b '$work/cookies' '$api/server-update' | jq -e '.updater.alive and .updater.version == \"$NEXT\"'"

check "a downgrade is refused" test "$(post server-update '{"version": "0.0.1"}')" = 400

echo "updating to $BROKEN, whose server does not start"
state=$(update "$BROKEN") || state=error
get server-update | jq '.update' >"$work/broken.json" || true
check "the broken release is rolled back" test "$state" = rolled_back
check "no migration ran, nothing to restore" jq -e '.migrated == false' "$work/broken.json"
check "the server runs $NEXT again" test "$(server_version)" = "monitorflow-server $NEXT"
check ".env pins $NEXT again" pinned "$next_server"
check "the API is ready again" curl -fsSk "$api/health/ready"

# A compromised server can only write requests: one for a release signed
# by another key changes nothing.
serve "$UNTRUSTED"
post server-update/check '' >/dev/null
check "a release signed by another key is not offered" jq -e '.latest == null and (.error | test("does not verify"))' "$work/answer"
compose exec -T server sh -c "printf '%s' '{\"id\": \"forged\", \"version\": \"$UNTRUSTED\", \"requested_by\": \"x\", \"requested_at\": \"2026-10-27T00:00:00Z\"}' >/var/lib/monitorflow/update/inbox/request.json"
forged_refused() { get server-update | jq -e '.update.id == "forged" and .update.state == "failed" and (.update.error | test("does not verify"))'; }
check "a forged request for it fails" until_true 60 forged_refused
check "and the server still runs $NEXT" test "$(server_version)" = "monitorflow-server $NEXT"

echo "backing up and restoring"
# The mirror signing key lives in its own volume and must stay in backups.
# Retention from the Settings page goes through the updater (ADR-0069).
code=$(curl -sSk -b "$work/cookies" -H 'content-type: application/json' -H 'x-monitorflow-csrf: 1' -o "$work/answer" \
    -w '%{http_code}' -X PUT -d '{"metrics_days": 45, "logs_days": null}' "$api/settings/retention")
check "retention is accepted" test "$code" = 202
metrics_flag() { docker inspect --format '{{json .Config.Cmd}}' "$(compose ps -q victoriametrics)" | grep -q 'retentionPeriod=45d'; }
check "the store restarts with the new retention" until_true 120 metrics_flag
retention_reported() { get settings/server | jq -e '.retention.metrics.value == "45d" and (.retention.applying | not)'; }
check "the page reports it" until_true 30 retention_reported
check "it is in .env" grep -qx 'UI_METRICS_RETENTION=45d' "$work/deploy/.env"

compose exec -T server monitorflow-server mirror key generate >/dev/null
backup_now() {
    [ "$(post backups '')" = 202 ] || return 1
    jq -r .id "$work/answer" >"$work/backup-id"
}
check "Back up now is accepted" until_true 120 backup_now
backup_done() {
    get backups | jq -e --arg id "$(cat "$work/backup-id")" '.last.id == $id and .last.state == "succeeded"' >/dev/null
}
check "the backup succeeds" until_true 300 backup_done
name=$(get backups | jq -r .last.file)
get "backups/$name" >"$work/backup.tar.gz" || true
check "it downloads" tar -tzf "$work/backup.tar.gz"
check "it holds the mirror signing key, not the tools' socket" \
    sh -c "tar -tzf '$work/backup.tar.gz' | grep -q '^serverdata/mirrors/gnupg/' && ! tar -tzf '$work/backup.tar.gz' | grep -q '^serverdata/mirrors/tools'"
check "the download is audited" test "$(psql "SELECT count(*) FROM audit_log WHERE action = 'server.backup.download'")" -ge 1
key() { compose exec -T server sha256sum /var/lib/monitorflow/server/mirrors/keys/monitorflow-archive.asc; }
ca() { compose exec -T server sha256sum /var/lib/monitorflow/server/ca/ca-key.pem; }
ca_before=$(ca)
key_before=$(key)
compose exec -T server monitorflow-server token create --role agent --id ci-lost --site lost --create-site >/dev/null
compose exec -T server sh -c 'echo stray >/var/lib/monitorflow/server/stray'
COMPOSE_PROJECT_NAME=$project COMPOSE_FILE="$work/deploy/docker-compose.yml:$work/deploy/docker-compose.test.yml" \
    "$work/deploy/restore.sh" "$work/backup.tar.gz" >"$work/restore.log" 2>&1 && restored=yes || restored=no
check "deploy/restore.sh succeeds" test "$restored" = yes
check "data written after the backup is gone" test "$(psql "SELECT count(*) FROM sites WHERE name = 'lost'")" = 0
check "data before it is back" test "$(psql "SELECT count(*) FROM sites WHERE name = 'kept'")" = 1
no_stray() { ! compose exec -T server test -e /var/lib/monitorflow/server/stray; }
check "the server data is the backup's" no_stray
check "the CA is the same" test "$(ca)" = "$ca_before"
check "the mirror signing key is the same" test "$(key)" = "$key_before"
check "the API is ready after the restore" curl -fsSk "$api/health/ready"

echo "a move to PostgreSQL $NEW_PG that fails is undone"
# The deployment as a release with PostgreSQL 17 ran it, on the data
# PostgreSQL 17 kept, and the release's updater asked to put its compose
# file in place, as the installer does. A CHECK that calls a function
# reading a table by an unqualified name works in PostgreSQL 17, and fails
# the restore: pg_restore runs with an empty search_path.
compose down >/dev/null 2>&1
docker volume rm "${project}_pgdata-$NEW_PG" >/dev/null
pg17 "$repo/deploy/docker-compose.yml" >"$work/pg17.yml"
# The updater wrote the file as root; the directory is ours.
rm -f "$work/deploy/docker-compose.yml"
cp "$work/pg17.yml" "$work/deploy/docker-compose.yml"
compose up -d --no-build --wait --wait-timeout 600 >/dev/null
check "PostgreSQL 17 runs on its data again" test "$(pg_major) $(moved_rows)" = "17 $rows_on_17"
# Its sessions are those of before the first move.
check "signing in works on it" until_true 120 login
psql "CREATE FUNCTION mf_sites(int) RETURNS boolean LANGUAGE sql AS 'SELECT count(*) + \$1 > 0 FROM sites';
      CREATE TABLE mf_check (n int CHECK (mf_sites(n))); INSERT INTO mf_check VALUES (1)" >/dev/null
compose stop updater >/dev/null 2>&1
compose run --rm --no-deps -T updater install-compose >"$work/install-compose.log" 2>&1 && failed_move=no || failed_move=yes
check "the move fails" test "$failed_move" = yes
check "because PostgreSQL $NEW_PG did not load the backup" grep -q "did not load the backup" "$work/install-compose.log"
check "the compose file of PostgreSQL 17 is back" cmp -s "$work/pg17.yml" "$work/deploy/docker-compose.yml"
check "PostgreSQL 17 runs, on its data as it was" test "$(pg_major) $(moved_rows)" = "17 $rows_on_17"
check "with what made the move fail" test "$(psql 'SELECT count(*) FROM mf_check')" = 1
check "the new volume is gone" bash -c "! docker volume inspect '${project}_pgdata-$NEW_PG' >/dev/null 2>&1"
check "the server runs on its own role again" until_true 60 runs_as_app
check "the API is ready" until_true 120 curl -fsSk "$api/health/ready"
move_undone() {
    get server-update | jq -e '.database | .state == "rolled_back" and .from == 17 and (.error | test("did not load the backup"))'
}
check "the update page says it was undone" move_undone
compose start updater >/dev/null 2>&1

if [ "$failed" -ne 0 ]; then
    cat "$work/restore.log" "$work/install-compose.log" 2>/dev/null || true
    cat "$work/next.json" "$work/broken.json" 2>/dev/null || true
    compose logs --tail 80 updater server
    exit 1
fi
echo "server update test passed"
