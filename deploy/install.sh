#!/bin/sh
# Installs, upgrades or removes the MonitorFlow agent on any Linux
# distribution with systemd, as the manual steps of docs/deploy-agent.md do
# (ADR-0052, ADR-0063), or a relay with MF_ROLE=relay, as those of
# docs/deploy-relay.md (ADR-0055):
#
#   curl -fsSL https://github.com/Kidoly/monitorflow/releases/latest/download/install.sh \
#     | sudo MF_SERVER=relay1.example.com:7443 MF_TOKEN=mfe1.… sh
#
# Settings, from the environment:
#   MF_ROLE          agent (the default) or relay.
#   MF_SERVER        host:port (or https URL) of the upstream, server or
#                    relay. Required on the first install; port 7443 by
#                    default. IPv6 addresses in brackets: [2001:db8::1]:7443
#   MF_TOKEN         the token of the site's install command (agents,
#                    ADR-0073) or a single-use token. Required on the first
#                    install.
#   MF_ENROLL        host:port (or https URL) where the central server takes
#                    first connections. Defaults to MF_SERVER's host on port 7445;
#                    set it when MF_SERVER is a relay.
#   MF_MIRROR_URL    relay only: the http(s) URL this relay's agents reach
#                    its mirror listener at, like http://relay1.example.com:7480;
#                    turns on the relay's copy of the mirrors (ADR-0034).
#   MF_MIRROR=1      relay only: the same, at the first of the relay's
#                    confirmed names on port 7480 (ADR-0066).
#   MF_VERSION       release to install from GitHub, like 0.2.0; latest by
#                    default.
#   MF_DOWNLOAD_URL  https URL of a directory holding the release files,
#                    for sites that serve them themselves.
#   MF_SUMS_SHA256   SHA-256 of the release's SHA256SUMS, as in the commands
#                    of the central server (ADR-0054). Every file is then
#                    checked against it, so downloads do not check the
#                    certificate (still HTTPS only).
#   MF_TIMEOUT       seconds to wait for the first connection; 120 by default.
#   MF_REQUIRE_SIGNATURE=1  fail when OpenSSL 3 is missing and the
#                    release signature cannot be checked.
#   MF_ALLOW_UNSIGNED=1  install a release without SHA256SUMS.sig, like
#                    0.1.0, checking its checksums only.
#   MF_ALLOW_COMMANDS=1  agent only: let it run the shell commands of AI
#                    remediation (commands.shell), also on a host already
#                    installed; 0 takes that back. Unset keeps what is there.
#                    Either value also undoes what the web interface set.
#   MF_AI_COMMANDS_FROM_WEB=1  agent only: let the web interface turn AI
#                    commands on and off (commands.from_web, ADR-0098); it
#                    can always turn them off. 0 takes that back.
#   MF_AI_ROOT_ACTIONS=0  agent only: refuse the AI root actions of ADR-0181
#                    (clear the package cache, vacuum the journal, prune
#                    unused Docker images, restart a service), which a new
#                    install allows (commands.root_actions); 1 allows them,
#                    also on a host already installed. Unset keeps what is
#                    there.
#   MF_ALLOW_SCRIPTS=1  agent only: let it run scripts of the central
#                    server's script library as its own user
#                    (commands.scripts, ADR-0189), also on a host already
#                    installed; 0 takes that back. Unset keeps what is there.
#   MF_SOFTWARE_FROM_WEB=1  agent only: let the central server install and
#                    remove software of its catalogue with apt or dnf
#                    (commands.software, ADR-0188), also on a host already
#                    installed; the web interface can then only turn it
#                    off. 0 takes that back. Unset keeps what is there.
#   MF_MAJOR_UPGRADES_FROM_WEB=1  agent only: allow major upgrades of the
#                    distribution from the web interface
#                    (packages.major_upgrades, ADR-0182), also on a host
#                    already installed; 0 takes that back. Unset keeps what
#                    is there.
#   MF_REMOTE_TERMINAL=1  agent only: let people of the roles the central
#                    server allows open a terminal on this host from its page,
#                    as the agent's user (remote.terminal, ADR-0190), also on a
#                    host already installed; 0 takes that back.
#   MF_REMOTE_FILES=1  agent only: let people of the roles the central
#                    server allows browse, download, send, rename, move and
#                    delete files on this host from its page, as the account
#                    terminals run as (remote.files, ADR-0198), also on a host
#                    already installed; 0 takes that back.
#   MF_REMOTE_PROCESSES=read|change  agent only: let people of the roles
#                    the central server allows see the processes of this
#                    host from its page, command lines included (read), and
#                    also end them (change) (remote.processes, ADR-0241),
#                    also on a host already installed; off (or 0) takes that
#                    back.
#   MF_REMOTE_SERVICES=read|change  agent only: the same for the services
#                    of this host: see them (read), and also start, stop,
#                    restart them and set their start at boot (change)
#                    (remote.services, ADR-0241); off (or 0) takes that back.
#   MF_REMOTE_TERMINAL_USER=name  agent only: the local account remote
#                    terminals run as (remote.terminal_user), through a root
#                    helper that checks each signed command; never root unless
#                    named here. "none" goes back to the agent's own user.
#   MF_UNINSTALL=1   remove the binary, service and sudo rules; keep the
#                    configuration and identity. With MF_PURGE=1, remove
#                    those and the service's user too.
set -eu

MF_ROLE=${MF_ROLE:-agent}
case $MF_ROLE in
    agent)
        RUN_USER=monitorflow
        # The previous binary and status of the last self-update (ADR-0053).
        STATE_DIR=/var/lib/monitorflow/self-update
        # What the root helpers trust, written by them (ADR-0108).
        HELPER_DIR=/var/lib/monitorflow/helper
        ;;
    relay)
        RUN_USER=monitorflow-relay
        STATE_DIR=/var/lib/monitorflow/relay-self-update
        HELPER_DIR=/var/lib/monitorflow/relay-helper
        ;;
    *)
        printf 'monitorflow: error: MF_ROLE must be agent or relay\n' >&2
        exit 1
        ;;
esac
RELEASES=https://github.com/Kidoly/monitorflow/releases
BIN=/usr/bin/monitorflow-$MF_ROLE
CONF_DIR=/etc/monitorflow
CONF=$CONF_DIR/$MF_ROLE.toml
ENV_FILE=$CONF_DIR/$MF_ROLE-enroll.env
# The certificate authority of the install command, for the root helpers.
CA_PIN=$CONF_DIR/$MF_ROLE-ca.pin
DATA_DIR=/var/lib/monitorflow/$MF_ROLE
SUDOERS=/etc/sudoers.d/monitorflow-$MF_ROLE
UNIT=/etc/systemd/system/monitorflow-$MF_ROLE.service
SERVICE=monitorflow-$MF_ROLE
ALLOW_COMMANDS=$UNIT.d/allow-commands.conf
FROM_WEB=$UNIT.d/ai-commands-from-web.conf
ALLOW_SCRIPTS=$UNIT.d/allow-scripts.conf

MF_SERVER=${MF_SERVER:-}
MF_TOKEN=${MF_TOKEN:-}
MF_ENROLL=${MF_ENROLL:-}
MF_VERSION=${MF_VERSION:-}
MF_DOWNLOAD_URL=${MF_DOWNLOAD_URL:-}
MF_SUMS_SHA256=${MF_SUMS_SHA256:-}
MF_TIMEOUT=${MF_TIMEOUT:-120}
MF_UNINSTALL=${MF_UNINSTALL:-}
MF_PURGE=${MF_PURGE:-}
MF_REQUIRE_SIGNATURE=${MF_REQUIRE_SIGNATURE:-}
MF_ALLOW_UNSIGNED=${MF_ALLOW_UNSIGNED:-}
MF_MIRROR_URL=${MF_MIRROR_URL:-}
MF_MIRROR=${MF_MIRROR:-}
MF_ALLOW_COMMANDS=${MF_ALLOW_COMMANDS:-}
MF_AI_COMMANDS_FROM_WEB=${MF_AI_COMMANDS_FROM_WEB:-}
MF_AI_ROOT_ACTIONS=${MF_AI_ROOT_ACTIONS:-}
MF_ALLOW_SCRIPTS=${MF_ALLOW_SCRIPTS:-}
MF_MAJOR_UPGRADES_FROM_WEB=${MF_MAJOR_UPGRADES_FROM_WEB:-}
MF_SOFTWARE_FROM_WEB=${MF_SOFTWARE_FROM_WEB:-}
MF_REMOTE_TERMINAL=${MF_REMOTE_TERMINAL:-}
MF_REMOTE_TERMINAL_USER=${MF_REMOTE_TERMINAL_USER:-}
MF_REMOTE_FILES=${MF_REMOTE_FILES:-}
MF_REMOTE_PROCESSES=${MF_REMOTE_PROCESSES:-}
MF_REMOTE_SERVICES=${MF_REMOTE_SERVICES:-}

# Public keys that sign releases (ADR-0053), filled in from
# deploy/release-keys.pem by deploy/release-files.sh.
RELEASE_KEYS='
@RELEASE_KEYS@
'

say() { printf 'monitorflow: %s\n' "$*"; }
die() {
    printf 'monitorflow: error: %s\n' "$*" >&2
    exit 1
}

enrolled() { [ -s "$DATA_DIR/tls/cert.pem" ] && [ -s "$DATA_DIR/tls/key.pem" ]; }

# `https://host:port` from host:port, [v6]:port, a bare host or an https
# URL; $3 is the default port. The agent or relay checks the rest when it
# loads its configuration.
to_url() {
    case $1 in
        https://*[!A-Za-z0-9.:_/\[\]-]*) die "$2 must be host:port or an https:// URL like https://monitorflow.example.com:$3" ;;
        https://?*)
            printf '%s' "$1"
            return
            ;;
        *://*) die "$2 must be host:port or an https:// URL" ;;
        *[!A-Za-z0-9.:_\[\]-]*) die "$2 must be host:port, like monitorflow.example.com:7443" ;;
        \[*\]:*) printf 'https://%s' "$1" ;;
        \[*\]) printf 'https://%s:%s' "$1" "$3" ;;
        *:*:*) die "$2: write an IPv6 address in brackets, like [2001:db8::1]:$3" ;;
        *:*) printf 'https://%s' "$1" ;;
        *) printf 'https://%s:%s' "$1" "$3" ;;
    esac
}

# With MF_SUMS_SHA256 the content is pinned, not the certificate: hosts
# need not trust the central server's web certificate (ADR-0054).
try_fetch() {
    if command -v curl >/dev/null 2>&1; then
        if [ -n "$MF_SUMS_SHA256" ]; then
            curl -fsSL --proto '=https' --tlsv1.2 --insecure -o "$2" "$1"
        else
            curl -fsSL --proto '=https' --tlsv1.2 -o "$2" "$1"
        fi
    elif command -v wget >/dev/null 2>&1; then
        if [ -n "$MF_SUMS_SHA256" ]; then
            wget -q --https-only --no-check-certificate -O "$2" "$1"
        else
            wget -q --https-only -O "$2" "$1"
        fi
    else
        die "curl or wget is needed to download the $MF_ROLE"
    fi
}

fetch() { try_fetch "$1" "$2" || die "cannot download $1"; }

# Checks SHA256SUMS.sig against the release keys with OpenSSL 3, whatever
# served the files. Without a key (an installer run from the repository)
# or OpenSSL 3, only the checksums are checked, as before.
verify_signature() {
    case $RELEASE_KEYS in
        *'BEGIN PUBLIC KEY'*) ;;
        *)
            [ "$MF_REQUIRE_SIGNATURE" != 1 ] || die "this installer carries no release key, so the release signature cannot be checked (MF_REQUIRE_SIGNATURE=1): use the installer published with a release"
            say "warning: this installer carries no release key; checking checksums only"
            return
            ;;
    esac
    if ! command -v openssl >/dev/null 2>&1 || ! openssl pkeyutl -help 2>&1 | grep -q -- -rawin; then
        [ "$MF_REQUIRE_SIGNATURE" != 1 ] || die "OpenSSL 3 is needed to check the release signature (MF_REQUIRE_SIGNATURE=1)"
        if [ -n "$MF_SUMS_SHA256" ]; then
            say "OpenSSL 3 is not installed, so the release signature is not checked; SHA256SUMS matches MF_SUMS_SHA256"
        else
            say "warning: OpenSSL 3 is not installed, so the release signature is not checked; checking checksums only"
        fi
        return
    fi
    if ! try_fetch "$base/SHA256SUMS.sig" "$tmp/SHA256SUMS.sig"; then
        [ "$MF_ALLOW_UNSIGNED" = 1 ] || die "cannot download $base/SHA256SUMS.sig: releases before 0.2.0 are not signed; MF_ALLOW_UNSIGNED=1 installs one with its checksums checked only"
        say "warning: unsigned release; checking checksums only (MF_ALLOW_UNSIGNED=1)"
        return
    fi
    # One file per key; any of them may have signed (key rotation).
    printf '%s\n' "$RELEASE_KEYS" | awk -v dir="$tmp" '
        /BEGIN PUBLIC KEY/ { n++; inside = 1 }
        inside { print > (dir "/release-key-" n ".pem") }
        /END PUBLIC KEY/ { inside = 0; close(dir "/release-key-" n ".pem") }'
    for key in "$tmp"/release-key-*.pem; do
        if openssl pkeyutl -verify -pubin -inkey "$key" -rawin -in "$tmp/SHA256SUMS" \
            -sigfile "$tmp/SHA256SUMS.sig" >/dev/null 2>&1; then
            say "release signature verified"
            return
        fi
    done
    die "SHA256SUMS.sig does not verify against the release keys: the files were tampered with or are not a MonitorFlow release; nothing was installed"
}

# Fails unless $tmp/$1 has the checksum SHA256SUMS lists for it.
verify() {
    expected=$(awk -v name="$1" '$2 == name || $2 == "*" name { print $1 }' "$tmp/SHA256SUMS")
    [ -n "$expected" ] || die "$1 is not listed in SHA256SUMS"
    actual=$(sha256sum "$tmp/$1" | cut -d ' ' -f 1)
    [ "$actual" = "$expected" ] || die "checksum mismatch for $1: the download is corrupt or was tampered with; nothing was installed"
}

# Checks the agent-only setting named $1: unset, 0 or 1.
check_flag() {
    eval "value=\${$1}"
    case $value in
        '' | 0 | 1) ;;
        *) die "$1 must be 1 or 0" ;;
    esac
    [ -z "$value" ] || [ "$MF_ROLE" = agent ] || die "$1 is for agents"
}

# Checks $1, the consent of one tool of the server's page (ADR-0241):
# read, change, off or 0, or unset.
check_tool() {
    eval "value=\${$1}"
    case $value in
        '' | 0 | off | read | change) ;;
        *) die "$1 must be read, change or off" ;;
    esac
    [ -z "$value" ] || [ "$MF_ROLE" = agent ] || die "$1 is for agents"
}

# Sets the consent of tool $2 to $1 (read, change, off or 0; nothing when
# unset) with `remote-access`, and says what it allows; $3 names what the
# tool shows, $4 what it changes and $5 is the variable.
tool_access() {
    case $1 in
        '') return ;;
        0 | off)
            "$BIN" --config "$CONF" remote-access "$2" off >/dev/null
            say "the $2 tab is refused on this machine"
            ;;
        read)
            "$BIN" --config "$CONF" remote-access "$2" read >/dev/null
            say "people allowed on the central server can see $3 on this machine from its page; $5=off takes that back"
            ;;
        change)
            "$BIN" --config "$CONF" remote-access "$2" change >/dev/null
            say "people allowed on the central server can see $3 on this machine from its page, and $4; $5=off takes that back"
            ;;
    esac
}

# With $1 = 1, writes the unit's drop-in $2, which sets $3=true, and says
# $4; with $1 = 0, removes it and says $5, if any. A drop-in outlives
# agent.toml edits and self-updates of the unit.
drop_in() {
    case $1 in
        1)
            install -d -m 0755 "$UNIT.d"
            printf '[Service]\nEnvironment=%s=true\n' "$3" >"$2"
            say "$4"
            ;;
        0)
            rm -f "$2"
            [ -z "$5" ] || say "$5"
            ;;
    esac
}

# With $1 = 1 or 0, turns the agent.toml setting of the subcommand $2 on or
# off and says $3 or $4. agent.toml is root's: the agent's user cannot
# change it, and the root helpers read it themselves.
toml_switch() {
    case $1 in
        1)
            # shellcheck disable=SC2086 # $2 is a subcommand of one or two words
            "$BIN" --config "$CONF" $2 on >/dev/null
            say "$3"
            ;;
        0)
            # shellcheck disable=SC2086
            "$BIN" --config "$CONF" $2 off >/dev/null
            say "$4"
            ;;
    esac
}

# Sets $base, the https URL of the release files: MF_DOWNLOAD_URL, or the
# GitHub release of MF_VERSION. Both are checked: the URL also goes into
# messages and files.
release_base() {
    case $MF_VERSION in
        *[!0-9A-Za-z.-]*) die "MF_VERSION must be a release version like 0.2.0" ;;
    esac
    if [ -n "$MF_DOWNLOAD_URL" ]; then
        [ -z "$MF_VERSION" ] || die "MF_VERSION selects a GitHub release; with MF_DOWNLOAD_URL, point it at the files of that version instead"
        base=${MF_DOWNLOAD_URL%/}
    elif [ -z "$MF_VERSION" ] || [ "$MF_VERSION" = latest ]; then
        base=$RELEASES/latest/download
    else
        base=$RELEASES/download/v${MF_VERSION#v}
    fi
    case $base in
        https://*[!A-Za-z0-9.:_/~%@+=,\[\]-]*) die "MF_DOWNLOAD_URL must be an https:// URL without spaces or quotes" ;;
        https://?*) ;;
        *) die "MF_DOWNLOAD_URL must be an https:// URL" ;;
    esac
}

uninstall() {
    if [ -f "$UNIT" ]; then
        systemctl disable --now "$SERVICE" >/dev/null 2>&1 || true
        rm -f "$UNIT" "$ALLOW_COMMANDS" "$FROM_WEB" "$ALLOW_SCRIPTS"
        rmdir "$UNIT.d" 2>/dev/null || true
        systemctl daemon-reload
    fi
    rm -f "$BIN" "$SUDOERS" "$ENV_FILE" "$CA_PIN"
    rm -rf "$STATE_DIR" "$HELPER_DIR"
    if [ "$MF_PURGE" = 1 ]; then
        rm -rf "$CONF" "$DATA_DIR"
        rmdir "$CONF_DIR" /var/lib/monitorflow 2>/dev/null || true
        # Only the user this installer made, whose home was the service's data.
        if [ "$(getent passwd "$RUN_USER" | cut -d : -f 6)" = "$DATA_DIR" ]; then
            userdel "$RUN_USER"
        fi
        say "$MF_ROLE removed, with its configuration, identity and user"
    else
        say "$MF_ROLE removed; $CONF and the identity in $DATA_DIR are kept (MF_PURGE=1 removes them)"
    fi
}

create_user() {
    id -u "$RUN_USER" >/dev/null 2>&1 && return
    nologin=/usr/sbin/nologin
    for shell in /usr/sbin/nologin /sbin/nologin /usr/bin/nologin; do
        if [ -x "$shell" ]; then
            nologin=$shell
            break
        fi
    done
    if getent group "$RUN_USER" >/dev/null; then
        group="-g $RUN_USER"
    else
        group=-U
    fi
    # shellcheck disable=SC2086 # $group is two words or one, never empty
    useradd --system $group --home-dir "$DATA_DIR" --no-create-home --shell "$nologin" "$RUN_USER"
}

install_sudoers() {
    if ! command -v visudo >/dev/null 2>&1; then
        say "warning: sudo is not installed; privileged commands and self-updates will fail until it is and $SUDOERS exists"
        return
    fi
    visudo -cqf "$tmp/$SERVICE-sudoers" || die "visudo refuses the downloaded sudo rules"
    # The whole configuration too, unless it failed before we touched it.
    if visudo -cq >/dev/null 2>&1; then
        install -o root -g root -m 0440 "$tmp/$SERVICE-sudoers" "$SUDOERS"
        if ! visudo -c >"$tmp/visudo.log" 2>&1; then
            rm -f "$SUDOERS"
            cat "$tmp/visudo.log" >&2
            die "sudo's configuration fails visudo -c with $SUDOERS, which was removed again"
        fi
    else
        install -o root -g root -m 0440 "$tmp/$SERVICE-sudoers" "$SUDOERS"
        visudo -c >&2 || true
        say "warning: sudo's configuration already failed visudo -c before $SUDOERS was added; fix it, or the $MF_ROLE's sudo rules may not apply"
    fi
}

# Writes relay.toml as docs/deploy-relay.md shows it: the upstream, the
# enrollment endpoint when given, and the mirror copy with MF_MIRROR_URL
# or MF_MIRROR.
write_relay_config() {
    {
        printf '# MonitorFlow relay (docs/deploy-relay.md), written by install.sh.\n'
        printf '# Every key and its default: deploy/config/relay.example.toml.\n'
        printf 'upstream_url = "%s"\n' "$upstream_url"
        [ -z "$enroll_url" ] || printf 'enroll_url = "%s"\n' "$enroll_url"
        if [ -n "$MF_MIRROR_URL" ]; then
            printf '\n[mirror]\nenabled = true\npublic_url = "%s"\n' "$MF_MIRROR_URL"
        elif [ "$MF_MIRROR" = 1 ]; then
            printf '\n[mirror]\nenabled = true\n'
        fi
    } >"$tmp/relay.toml"
    install -o root -g "$RUN_USER" -m 0640 "$tmp/relay.toml" "$CONF"
}

# Records the certificate authority of the install command's token for the
# root helpers, which act only on commands it signed (ADR-0108). They work
# without it on a machine that was connected before, so a failure warns.
pin_ca() {
    [ -n "$MF_TOKEN" ] || return 0
    if pinned=$(MONITORFLOW_ENROLLMENT_TOKEN=$MF_TOKEN "$BIN" --config "$CONF" pin-ca 2>&1); then
        chmod 0644 "$CA_PIN" 2>/dev/null || true
        say "$pinned"
    else
        say "warning: cannot record the certificate authority of the install command: $pinned"
    fi
}

# Waits for the identity the first start writes. Fails as soon as the service
# exits, as on a refused token, or after MF_TIMEOUT seconds.
wait_for_enrollment() {
    pid=$(systemctl show -p MainPID --value "$SERVICE")
    waited=0
    until enrolled; do
        now=$(systemctl show -p MainPID --value "$SERVICE")
        if [ "$now" != "$pid" ] || [ "$now" = 0 ] || [ "$waited" -ge "$MF_TIMEOUT" ]; then
            systemctl stop "$SERVICE" || true
            rm -f "$ENV_FILE"
            if [ "$waited" -ge "$MF_TIMEOUT" ]; then
                say "the $MF_ROLE did not connect within $MF_TIMEOUT seconds"
            else
                say "the $MF_ROLE stopped before it connected"
            fi
            journalctl -u "$SERVICE" -n 15 --no-pager >&2 || true
            die "connecting failed; see journalctl -u $SERVICE. Check MF_SERVER, MF_ENROLL and that the install command is still valid, then run the installer again"
        fi
        sleep 1
        waited=$((waited + 1))
    done
    rm -f "$ENV_FILE"
}

# Everything that changes the machine is in main, called on the last line:
# a download cut short (curl | sh) is a syntax error and runs none of it.
main() {
    [ "$(id -u)" -eq 0 ] || die "run as root, like: curl -fsSL …/install.sh | sudo MF_SERVER=… MF_TOKEN=… sh"
    [ "$(uname -s)" = Linux ] || die "this installer is for Linux; see docs/deploy-agent.md for Windows"

    if [ "$MF_UNINSTALL" = 1 ]; then
        uninstall
        exit 0
    fi

    # What the installer cannot do without, said before anything changes. The
    # distribution does not matter (ADR-0063).
    [ -d /run/systemd/system ] || die "this installer needs systemd, which keeps the $MF_ROLE running, and systemd is not running here; on another init system, run the binary as in docs/deploy-$MF_ROLE.md"
    for tool in awk install sha256sum systemctl useradd; do
        command -v "$tool" >/dev/null 2>&1 || die "this installer needs $tool: install it with your package manager and run the installer again"
    done
    for dir in /usr/bin /etc/systemd/system; do
        [ -w "$dir" ] || die "$dir is read-only on this machine, as on image-based systems, and the $MF_ROLE installs there"
    done

    case $(uname -m) in
        x86_64 | amd64) arch=x86_64 ;;
        aarch64 | arm64) arch=aarch64 ;;
        *) die "no $MF_ROLE build for $(uname -m); x86_64 and aarch64 are available" ;;
    esac
    case $MF_TIMEOUT in
        '' | *[!0-9]*) die "MF_TIMEOUT must be a number of seconds" ;;
    esac
    case $MF_SUMS_SHA256 in
        '') ;;
        *[!0-9A-Fa-f]*) die "MF_SUMS_SHA256 must be a SHA-256 in hex" ;;
        *)
            [ ${#MF_SUMS_SHA256} -eq 64 ] || die "MF_SUMS_SHA256 must be a SHA-256 in hex"
            MF_SUMS_SHA256=$(printf '%s' "$MF_SUMS_SHA256" | tr 'A-F' 'a-f')
            ;;
    esac
    [ -z "$MF_MIRROR" ] || [ "$MF_ROLE" = relay ] || die "MF_MIRROR is for relays (MF_ROLE=relay)"
    if [ -n "$MF_MIRROR_URL" ]; then
        [ "$MF_ROLE" = relay ] || die "MF_MIRROR_URL is for relays (MF_ROLE=relay)"
        case $MF_MIRROR_URL in
            http://*[!A-Za-z0-9.:_/\[\]-]* | https://*[!A-Za-z0-9.:_/\[\]-]*) die "MF_MIRROR_URL must be an http(s) URL like http://relay1.example.com:7480" ;;
            http://?* | https://?*) ;;
            *) die "MF_MIRROR_URL must be an http(s) URL like http://relay1.example.com:7480" ;;
        esac
    fi
    for flag in MF_ALLOW_COMMANDS MF_AI_COMMANDS_FROM_WEB MF_AI_ROOT_ACTIONS MF_ALLOW_SCRIPTS \
        MF_MAJOR_UPGRADES_FROM_WEB MF_SOFTWARE_FROM_WEB MF_REMOTE_TERMINAL MF_REMOTE_FILES; do
        check_flag "$flag"
    done
    for tool in MF_REMOTE_PROCESSES MF_REMOTE_SERVICES; do
        check_tool "$tool"
    done
    if [ -n "$MF_REMOTE_TERMINAL_USER" ]; then
        [ "$MF_ROLE" = agent ] || die "MF_REMOTE_TERMINAL_USER is for agents"
        case $MF_REMOTE_TERMINAL_USER in
            none) ;;
            [a-z_]*[!a-z0-9_.-]* | [!a-z_]*) die "MF_REMOTE_TERMINAL_USER must be a local account name, or none" ;;
            *) getent passwd "$MF_REMOTE_TERMINAL_USER" >/dev/null || die "MF_REMOTE_TERMINAL_USER: no local account $MF_REMOTE_TERMINAL_USER" ;;
        esac
    fi

    release_base

    # Check every input before changing anything.
    if enrolled; then
        [ -z "$MF_TOKEN" ] || say "already connected: MF_TOKEN is not used. If this machine was removed in the web interface, run the uninstall command it shows, then this one again"
    else
        [ -n "$MF_TOKEN" ] || die "MF_TOKEN is required: copy the command from the web interface (Settings › Add servers)"
        case $MF_TOKEN in
            *[!A-Za-z0-9._-]* | *.*.*.*) die "MF_TOKEN is not a MonitorFlow token (mfe1.…)" ;;
            mfe1.?*.?*) ;;
            *) die "MF_TOKEN is not a MonitorFlow token (mfe1.…)" ;;
        esac
    fi
    upstream_url=
    enroll_url=
    if [ -f "$CONF" ]; then
        [ -z "$MF_SERVER$MF_ENROLL$MF_MIRROR_URL$MF_MIRROR" ] || say "keeping the existing $CONF: MF_SERVER, MF_ENROLL, MF_MIRROR_URL and MF_MIRROR are not used"
    else
        [ -n "$MF_SERVER" ] || die "MF_SERVER is required: the host:port of the central server or relay the $MF_ROLE connects to"
        upstream_url=$(to_url "$MF_SERVER" MF_SERVER 7443)
        [ -z "$MF_ENROLL" ] || enroll_url=$(to_url "$MF_ENROLL" MF_ENROLL 7445)
    fi

    tmp=$(mktemp -d)
    trap 'rm -rf "$tmp"' EXIT
    trap 'exit 1' INT TERM

    asset=$SERVICE-linux-$arch
    say "downloading $asset from $base"
    for file in SHA256SUMS "$asset" "$SERVICE.service" "$SERVICE-sudoers"; do
        fetch "$base/$file" "$tmp/$file"
    done
    if [ -n "$MF_SUMS_SHA256" ]; then
        [ "$(sha256sum "$tmp/SHA256SUMS" | cut -d ' ' -f 1)" = "$MF_SUMS_SHA256" ] \
            || die "SHA256SUMS from $base does not match MF_SUMS_SHA256: another release, or tampered with; nothing was installed"
    fi
    verify_signature
    for file in "$asset" "$SERVICE.service" "$SERVICE-sudoers"; do
        verify "$file"
    done
    chmod 0755 "$tmp/$asset"
    version=$("$tmp/$asset" --version) || die "the downloaded $MF_ROLE does not run on this machine"

    create_user
    install -d -o "$RUN_USER" -g "$RUN_USER" -m 0700 "$DATA_DIR"
    install -d -o root -g root -m 0755 "$CONF_DIR"
    # A rename, so a running service keeps its file until it restarts.
    install -o root -g root -m 0755 "$tmp/$asset" "$BIN.new"
    mv -f "$BIN.new" "$BIN"
    install_sudoers
    # systemd refuses to start a unit whose group is missing; every systemd
    # creates this one, but a trimmed image may not have it (ADR-0091).
    if ! getent group systemd-journal >/dev/null; then
        sed -i '/^SupplementaryGroups=systemd-journal$/d' "$tmp/$SERVICE.service"
    fi
    install -o root -g root -m 0644 "$tmp/$SERVICE.service" "$UNIT"
    drop_in "$MF_ALLOW_COMMANDS" "$ALLOW_COMMANDS" MONITORFLOW_COMMANDS_SHELL \
        "this agent will run the commands AI remediation sends; MF_ALLOW_COMMANDS=0 takes that back" ""
    # A choice made here wins over the last one from the web interface.
    [ -z "$MF_ALLOW_COMMANDS" ] || rm -f "$DATA_DIR/ai-commands"
    drop_in "$MF_AI_COMMANDS_FROM_WEB" "$FROM_WEB" MONITORFLOW_COMMANDS_FROM_WEB \
        "AI commands on this machine can be turned on and off from the web interface; MF_AI_COMMANDS_FROM_WEB=0 takes that back" \
        "the web interface can now only turn AI commands off on this machine"
    drop_in "$MF_ALLOW_SCRIPTS" "$ALLOW_SCRIPTS" MONITORFLOW_COMMANDS_SCRIPTS \
        "this agent will run scripts of the script library as its own user; MF_ALLOW_SCRIPTS=0 takes that back" \
        "this agent will refuse library scripts"
    rmdir "$UNIT.d" 2>/dev/null || true
    systemctl daemon-reload

    if [ -n "$upstream_url" ] && [ "$MF_ROLE" = relay ]; then
        write_relay_config
        say "wrote $CONF for $upstream_url"
    elif [ -n "$upstream_url" ]; then
        "$BIN" --config "$CONF" init-config --upstream-url "$upstream_url" --enroll-url "$enroll_url" >/dev/null
        chown root:"$RUN_USER" "$CONF"
        chmod 0640 "$CONF"
        say "wrote $CONF for $upstream_url"
    fi
    # In agent.toml, which the root helper reads itself (ADR-0181). A new
    # install allows root actions unless told otherwise; an existing one
    # keeps its choice unless MF_AI_ROOT_ACTIONS is given.
    if [ "$MF_ROLE" = agent ]; then
        root_actions=$MF_AI_ROOT_ACTIONS
        [ -n "$root_actions" ] || [ -z "$upstream_url" ] || root_actions=1
        toml_switch "$root_actions" "ai-commands root-actions" \
            "AI commands may ask for root actions on this machine while AI commands are on; MF_AI_ROOT_ACTIONS=0 takes that back" \
            "AI root actions are refused on this machine; MF_AI_ROOT_ACTIONS=1 allows them"
    fi
    # ADR-0182.
    toml_switch "$MF_MAJOR_UPGRADES_FROM_WEB" major-upgrades \
        "major upgrades of the distribution can be started from the web interface on this machine; MF_MAJOR_UPGRADES_FROM_WEB=0 takes that back" \
        "major upgrades from the web interface are refused on this machine"
    # ADR-0188. Either value also forgets a "turn off" from the web interface.
    toml_switch "$MF_SOFTWARE_FROM_WEB" software \
        "the central server can install and remove software of its catalogue on this machine; MF_SOFTWARE_FROM_WEB=0 takes that back" \
        "software installs from the web interface are refused on this machine"
    toml_switch "$MF_REMOTE_TERMINAL" "remote-access terminal" \
        "people allowed on the central server can open a terminal on this machine from its page; MF_REMOTE_TERMINAL=0 takes that back" \
        "remote terminals are refused on this machine"
    # ADR-0198.
    toml_switch "$MF_REMOTE_FILES" "remote-access files" \
        "people allowed on the central server can browse and transfer files on this machine from its page; MF_REMOTE_FILES=0 takes that back" \
        "file transfers are refused on this machine"
    # ADR-0241.
    tool_access "$MF_REMOTE_PROCESSES" processes "the processes" \
        "end them as root" MF_REMOTE_PROCESSES
    tool_access "$MF_REMOTE_SERVICES" services "the services" \
        "start, stop and restart them as root" MF_REMOTE_SERVICES
    case $MF_REMOTE_TERMINAL_USER in
        '') ;;
        none)
            "$BIN" --config "$CONF" remote-access terminal-user none >/dev/null
            say "remote terminals run as the agent's user $RUN_USER"
            ;;
        *)
            "$BIN" --config "$CONF" remote-access terminal-user "$MF_REMOTE_TERMINAL_USER" >/dev/null
            if [ "$MF_REMOTE_TERMINAL_USER" = root ]; then
                say "warning: remote terminals run as root, with every right on this machine; MF_REMOTE_TERMINAL_USER=none takes that back"
            else
                say "remote terminals run as $MF_REMOTE_TERMINAL_USER; MF_REMOTE_TERMINAL_USER=none takes that back"
            fi
            ;;
    esac

    pin_ca
    systemctl enable --quiet "$SERVICE"
    if enrolled; then
        systemctl restart "$SERVICE"
        say "$version installed; configuration and identity kept"
    else
        # Read by systemd as root; the service's user cannot read it (ADR-0007).
        rm -f "$ENV_FILE"
        (
            umask 077
            printf 'MONITORFLOW_ENROLLMENT_TOKEN=%s\n' "$MF_TOKEN" >"$ENV_FILE"
        )
        systemctl restart "$SERVICE"
        say "connecting…"
        wait_for_enrollment
        say "$version installed and connected"
    fi
    say "status: systemctl status $SERVICE, logs: journalctl -u $SERVICE"
}

main "$@"
