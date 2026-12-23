#!/bin/sh
# Check the settings, write the parts of the configuration that depend on them,
# wait for the generated files, and start Asterisk.
#
# RUSTERISK_EXTERNAL_ADDRESS  Public IPv4 address or name of the site. Leave it
#                             empty on a network without NAT.
# RUSTERISK_LOCAL_NETS        Networks that reach Asterisk without NAT, such as
#                             192.168.1.0/24,10.8.0.0/16.
# RUSTERISK_TIMEZONE          Such as Australia/Brisbane. Default UTC.
#
# With host networking:
# AMI_BIND   IPv4 address for AMI. By default, the address of "asterisk-control".
# WS_BIND    IPv4 address for port 8088. By default, the address phones use.
# WS_PERMIT  Networks that may use port 8088. By default, the network that
#            WS_BIND is on.
#
# For automated tests only. They can shorten these times, never extend them:
# RUSTERISK_TEST_RING_SECONDS      How long phones ring. Normally 30.
# RUSTERISK_TEST_MAX_CALL_SECONDS  Longest call. Normally 14400.
set -eu
umask 027

GENERATED=/etc/asterisk/generated
RUN=/run/asterisk
SPOOL=/var/spool/asterisk
# The last address that RUSTERISK_EXTERNAL_ADDRESS resolved to.
SAVED_ADDRESS=/var/lib/asterisk/external_address

log() {
    echo "entrypoint: $*"
}

fail() {
    log "ERROR: $*" >&2
    exit 1
}

# This shell is process 1, which ignores signals it does not handle.
trap 'log "Stopped before Asterisk started"; exit 143' TERM INT

# --- Checks. These values go into config files, so nothing else may pass. ---

OCTET='(25[0-5]|2[0-4][0-9]|1[0-9][0-9]|[1-9]?[0-9])'
IPV4="($OCTET\.){3}$OCTET"
LABEL='[A-Za-z0-9]([A-Za-z0-9-]{0,61}[A-Za-z0-9])?'

# matches PATTERN VALUE: the value is one line, and all of it matches.
matches() {
    [ "$(printf '%s\n' "$2" | wc -l)" -eq 1 ] \
        && printf '%s\n' "$2" | grep -Eqx -e "$1"
}

is_private() {
    matches "$IPV4" "$1" \
        && matches '(10|127|192\.168|172\.(1[6-9]|2[0-9]|3[01])|100\.(6[4-9]|[7-9][0-9]|1[01][0-9]|12[0-7]))\..*' "$1"
}

# Asterisk only logs an error if it cannot use an address, and runs without it.
require_private() {
    is_private "$2" || fail "$1 must be one private IPv4 address, not: $2"
    case "$2 $(hostname -I) " in
        127.* | *" $2 "*) ;;
        *) fail "$1 is $2, which is not an address of this machine" ;;
    esac
}

# networks NAME LIST: print a list of networks separated by commas, now by spaces.
networks() {
    printf '%s\n' "$2" | tr -s ', ' '\n' | while read -r net; do
        [ -n "$net" ] || continue
        matches "$IPV4/([89]|[12][0-9]|3[0-2])" "$net" \
            || fail "$1 must be IPv4 networks such as 192.168.1.0/24, not: $net"
        printf '%s ' "$net"
    done
}

# The network that an address of this machine is on, such as 172.18.0.0/16.
network_of() {
    perl -MSocket -e '
        my $address = unpack "N", inet_aton($ARGV[0]);
        my ($network, $bits) = $address >> 24 == 127 ? (127 << 24, 8) : ($address, 32);
        my $best = 0;
        open my $routes, "<", "/proc/net/route" or die;
        <$routes>;
        while (<$routes>) {
            my ($to, $gateway, $mask) = map { unpack "N", pack "L", hex } (split)[1, 2, 7];
            next if $gateway || $mask <= $best || ($address & $mask) != $to;
            ($network, $bits, $best) = ($to, unpack("%32b*", pack "N", $mask), $mask);
        }
        printf "%s/%d\n", inet_ntoa(pack "N", $network), $bits;' "$1"
}

# --- Time zone ---

timezone=${RUSTERISK_TIMEZONE:-UTC}
if ! matches '[A-Za-z0-9_+-]+(/[A-Za-z0-9_+-]+)*' "$timezone" \
    || [ ! -f "/usr/share/zoneinfo/$timezone" ]; then
    fail "RUSTERISK_TIMEZONE is not a known time zone: $timezone"
fi
# Asterisk reads /etc/localtime, which is a link to this. It ignores TZ.
ln -sfn "/usr/share/zoneinfo/$timezone" "$RUN/localtime"
export TZ="$timezone"

# --- Times for automated tests ---

# test_time VARIABLE NAME LONGEST VALUE
test_time() {
    [ -n "$4" ] || return 0
    [ -z "${RUSTERISK_EXTERNAL_ADDRESS:-}" ] \
        || fail "$1 is for tests. It cannot be used with RUSTERISK_EXTERNAL_ADDRESS"
    if ! matches '[1-9][0-9]{0,4}' "$4" || [ "$4" -gt "$3" ]; then
        fail "$1 must be from 1 to $3, not: $4"
    fi
    log "WARNING: $1 is set, so $2 is $4. Use it only for tests" >&2
    echo "$2 = $4" >> "$RUN/test_globals.conf"
}

: > "$RUN/test_globals.conf"
test_time RUSTERISK_TEST_RING_SECONDS RING_SECONDS 30 "${RUSTERISK_TEST_RING_SECONDS:-}"
test_time RUSTERISK_TEST_MAX_CALL_SECONDS MAX_CALL_SECONDS 14400 "${RUSTERISK_TEST_MAX_CALL_SECONDS:-}"

# --- AMI address ---

resolve_control() {
    getent ahostsv4 asterisk-control | awk '{ print $1 }' | sort -u
}

if [ -n "${AMI_BIND:-}" ]; then
    ami_bind=$AMI_BIND
else
    tries=0
    while ami_bind=$(resolve_control) && [ -z "$ami_bind" ]; do
        tries=$((tries + 1))
        [ "$tries" -lt 30 ] || fail "asterisk-control does not resolve. Is the control network attached?"
        sleep 1
    done
fi
require_private AMI_BIND "$ami_bind"

# The address phones use: the one that leads to the internet. If nothing does,
# the first one that is not for AMI. Connecting a UDP socket sends nothing.
own_address=$(perl -MIO::Socket::INET -e '
    my $s = IO::Socket::INET->new(Proto => "udp", PeerAddr => "192.0.2.1", PeerPort => 9);
    print $s->sockhost if $s;')
if [ -z "$own_address" ]; then
    own_address=$(hostname -I | tr ' ' '\n' | grep -Ex "$IPV4" | grep -Fvx "$ami_bind" | head -n 1)
fi
[ "$ami_bind" != "$own_address" ] \
    || fail "AMI cannot use $ami_bind, because phones use that address"

ami_network=$(network_of "$ami_bind")
log "AMI will listen on $ami_bind, for this network only: $ami_network"
echo "bindaddr = $ami_bind" > "$RUN/ami_bind.conf"
# Added to the user that the server generates. The server cannot know the network.
cat > "$RUN/ami_permit.conf" <<CONF
[rusterisk](+)
deny = 0.0.0.0/0
permit = $ami_network
CONF

# --- WebSocket address ---

ws_bind=${WS_BIND:-$own_address}
require_private WS_BIND "$ws_bind"
if [ -n "${WS_PERMIT:-}" ]; then
    ws_networks=$(networks WS_PERMIT "$WS_PERMIT")
else
    ws_networks=$(network_of "$ws_bind")
fi
log "WebSocket will listen on $ws_bind, for these networks only: $ws_networks"
{
    echo "bindaddr = $ws_bind"
    # Every path, not "/ws". Asterisk compares this one with capitals and the
    # real one without, so "/WS" would get past it.
    echo "[/]"
    echo "type = restriction"
    echo "deny = 0.0.0.0/0"
    for net in $ws_networks; do
        echo "permit = $net"
    done
} > "$RUN/http_bind.conf"

# --- Public address and local networks ---

# Find the address of a name. DNS may be down, for example when the router is
# still starting after a power cut. Then use the last known address, because
# phones inside the site are waiting.
resolve_external() {
    for _ in 1 2 3; do
        address=$(timeout 5 getent ahostsv4 "$1" | awk 'NR == 1 { print $1 }')
        if [ -n "$address" ]; then
            echo "$1 $address" > "$SAVED_ADDRESS"
            echo "$address"
            return
        fi
        [ ! -r "$SAVED_ADDRESS" ] || address=$(awk -v name="$1" '$1 == name { print $2 }' "$SAVED_ADDRESS")
        if [ -n "$address" ]; then
            log "WARNING: $1 does not resolve. Using its last known address" >&2
            echo "$address"
            return
        fi
        sleep 1
    done
}

external=${RUSTERISK_EXTERNAL_ADDRESS:-}
if [ -n "$external" ] && ! matches "$IPV4" "$external"; then
    if [ "${#external}" -gt 253 ] || ! matches "($LABEL\.)+[A-Za-z]([A-Za-z0-9-]{0,61}[A-Za-z0-9])?" "$external"; then
        fail "RUSTERISK_EXTERNAL_ADDRESS must be one IPv4 address or name, not: $external"
    fi
    name=$external
    external=$(resolve_external "$name")
    if [ -z "$external" ]; then
        log "ERROR: $name does not resolve. Phones outside the site will have no audio until this container is restarted" >&2
    elif ! matches "$IPV4" "$external"; then
        fail "$name does not resolve to an IPv4 address: $external"
    fi
fi
case "$external" in
    0.* | 127.*) fail "RUSTERISK_EXTERNAL_ADDRESS cannot be $external" ;;
esac
local_nets=$(networks RUSTERISK_LOCAL_NETS "${RUSTERISK_LOCAL_NETS:-}")

: > "$RUN/pjsip_nat.conf"
echo "ice_deny = $ami_bind/32" > "$RUN/rtp_ice.conf"
if [ -n "$external" ]; then
    log "Phones will use $external, except in these networks: ${local_nets:-none}"
    ! is_private "$external" || log "WARNING: $external is a private address" >&2
    {
        echo "external_media_address = $external"
        echo "external_signaling_address = $external"
        # Asterisk replaces only addresses that are in a local network, and that
        # includes its own.
        for net in "$own_address/32" $local_nets; do
            echo "local_net = $net"
        done
    } > "$RUN/pjsip_nat.conf"
    {
        echo "[ice_host_candidates]"
        echo "$own_address => $external,include_local_address"
    } >> "$RUN/rtp_ice.conf"
fi

# --- Generated files ---

missing_files() {
    for name in manager_users.conf pjsip_devices.conf directory.conf; do
        [ -r "$GENERATED/$name" ] || printf ' %s' "$name"
    done
}

waited=0
while missing=$(missing_files) && [ -n "$missing" ]; do
    if [ $((waited % 30)) -eq 0 ]; then
        log "Waiting for the server to write:$missing"
    fi
    sleep 1
    waited=$((waited + 1))
done

# --- Start ---

mkdir -p "$SPOOL/log/cdr-csv" "$SPOOL/voicemail" "$SPOOL/tmp"

# If a port is taken, Asterisk logs an error and runs without it. Without SIP it
# is useless, so stop it, and the container runtime will start it again.
check_ports() {
    tries=0
    until asterisk -rx 'core waitfullybooted' > /dev/null 2>&1; do
        tries=$((tries + 1))
        [ "$tries" -lt 120 ] || return 0
        sleep 1
    done
    case "$(asterisk -rx 'pjsip show transports' 2>&1)" in
        *transport-udp*) ;;
        *"No objects found"* | *transport-ws*)
            log "ERROR: SIP is not running. Is another program using UDP port 5060? Stopping, so that the container can be restarted" >&2
            # Asterisk took over the process ID of this script.
            kill -TERM $$
            return 0
            ;;
        *) log "WARNING: Could not check whether SIP is running" >&2 ;;
    esac
    asterisk -rx 'http show status' | grep -q 'Bound to' \
        || log "ERROR: Mobile phones cannot connect. Is another program using TCP port 8088?" >&2
}
check_ports &

# exec, so that Asterisk gets the stop signal itself.
exec /usr/sbin/asterisk -f -C /etc/asterisk/asterisk.conf "$@"
