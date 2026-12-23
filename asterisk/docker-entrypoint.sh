#!/bin/sh
# Write the parts of the configuration that depend on this site, wait for the
# generated files, and start Asterisk.
#
# RUSTERISK_EXTERNAL_ADDRESS  Public IPv4 address or name of the site. Leave it
#                             empty on a network without NAT.
# RUSTERISK_LOCAL_NETS        Networks that reach Asterisk without NAT, such as
#                             192.168.1.0/24,10.8.0.0/16. By default, the
#                             network that Asterisk itself is on.
# RUSTERISK_TIMEZONE          Such as Australia/Brisbane. Default UTC.
#
# With host networking:
# AMI_BIND   This machine's address on the Docker bridge that the server is on.
#            Every container on that bridge may then connect to AMI.
# WS_BIND    This machine's address on the bridge that the TLS proxy is on.
# WS_PERMIT  Networks that may use port 8088: the proxy. Default 127.0.0.1.
#
# For automated tests only. They can shorten these times, never extend them:
# RUSTERISK_TEST_RING_SECONDS      How long phones ring. Normally 30.
# RUSTERISK_TEST_MAX_CALL_SECONDS  Longest call. Normally 14400.
#
# A wrong setting is reported and ignored. It never stops Asterisk, because then
# nobody could make a call, not even to an emergency number.
#
# Tested by tests/entrypoint.sh, which the image build runs.
set -eu
umask 027

GENERATED=/etc/asterisk/generated
RUN=/run/asterisk
SPOOL=/var/spool/asterisk
# The last address that RUSTERISK_EXTERNAL_ADDRESS resolved to.
SAVED_ADDRESS=/var/lib/asterisk/external_address
ROUTES=/proc/net/route
INTERFACES=/sys/class/net
# Call records: the size of one file in bytes, and how many old ones to keep.
RECORDS_SIZE=10000000
RECORDS_KEPT=9

log() {
    echo "entrypoint: $*"
}

error() {
    log "ERROR: $*" >&2
}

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

is_ours() {
    case "$1 $(addresses) " in
        127.* | *" $1 "*) ;;
        *) return 1 ;;
    esac
}

# usable NAME ADDRESS: whether AMI or port 8088 may listen there.
usable() {
    if ! is_private "$2"; then
        error "$1 must be one private IPv4 address, not: $2"
    elif ! is_ours "$2"; then
        error "$1 is $2, which is not an address of this machine"
    elif [ "$2" = "$main_address" ] && [ "$1" = AMI_BIND ]; then
        error "AMI cannot use $2, because phones use that address"
    elif [ "$2" = "${AMI_BIND:-}" ] && [ "$1" = AMI_BIND ] && ! is_internal "$2"; then
        error "AMI_BIND is $2, which is not this machine's address on a Docker bridge"
    else
        return 0
    fi
    return 1
}

# networks NAME LIST: print the networks in a list separated by commas.
networks() {
    printf '%s\n' "$2" | tr -s ', ' '\n' | while read -r net; do
        if matches "$IPV4/([89]|[12][0-9]|3[0-2])" "$net"; then
            printf '%s ' "$net"
        elif [ -n "$net" ]; then
            error "Ignoring part of $1. It must be IPv4 networks such as 192.168.1.0/24, not: $net"
        fi
    done
}

# --- Facts about this machine ---

addresses() {
    hostname -I
}

# Every IPv4 address of a name.
lookup() {
    timeout 5 getent ahostsv4 "$1" | awk '!seen[$1]++ { print $1 }'
}

# The address that leads to the internet. Connecting a UDP socket sends nothing.
default_address() {
    perl -MIO::Socket::INET -e '
        my $s = IO::Socket::INET->new(Proto => "udp", PeerAddr => "192.0.2.1", PeerPort => 9);
        print $s->sockhost if $s;'
}

# The network that an address of this machine is on, and its interface, such as
# 172.18.0.0/16 docker0. There is no interface if there is no route.
route_of() {
    perl -MSocket -e '
        my $address = unpack "N", inet_aton($ARGV[0]);
        my ($network, $bits) = $address >> 24 == 127 ? (127 << 24, 8) : ($address, 32);
        my ($interface, $best) = ("", 0);
        open my $routes, "<", $ARGV[1] or die;
        <$routes>;
        while (<$routes>) {
            my ($name, @fields) = (split)[0, 1, 2, 7];
            my ($to, $gateway, $mask) = map { unpack "N", pack "L", hex } @fields;
            next if $gateway || $mask <= $best || ($address & $mask) != $to;
            ($network, $bits, $best) = ($to, unpack("%32b*", pack "N", $mask), $mask);
            $interface = $name;
        }
        printf "%s/%d %s\n", inet_ntoa(pack "N", $network), $bits, $interface;' "$1" "$ROUTES"
}

network_of() {
    route_of "$1" | cut -d ' ' -f 1
}

# Whether only this machine and its containers can be on an address's network.
is_internal() {
    case "$1" in
        127.*) return 0 ;;
    esac
    interface=$(route_of "$1" | cut -d ' ' -f 2)
    [ -n "$interface" ] && [ -d "$INTERFACES/$interface/bridge" ]
}

# Sets main_address, the address that Asterisk gives to phones. After a power cut
# the network may still be coming up, and the only addresses are then Docker's.
# This matters only with a public address, so only then is it worth a wait.
find_main_address() {
    tries=0
    while main_address=$(default_address) && [ -z "$main_address" ]; do
        tries=$((tries + 1))
        if [ -z "${RUSTERISK_EXTERNAL_ADDRESS:-}" ] || [ "$tries" -ge 15 ]; then
            return
        fi
        sleep 1
    done
}

# --- Time zone ---

set_timezone() {
    timezone=${RUSTERISK_TIMEZONE:-UTC}
    if ! matches '[A-Za-z0-9_+-]+(/[A-Za-z0-9_+-]+)*' "$timezone" \
        || [ ! -f "/usr/share/zoneinfo/$timezone" ]; then
        error "Using UTC, because RUSTERISK_TIMEZONE is not a known time zone: $timezone"
        timezone=UTC
    fi
    # Asterisk reads /etc/localtime, which is a link to this. It ignores TZ.
    ln -sfn "/usr/share/zoneinfo/$timezone" "$RUN/localtime"
    export TZ="$timezone"
}

# --- Times for automated tests ---

# test_time VARIABLE NAME LONGEST VALUE
test_time() {
    if [ -z "$4" ]; then
        return
    elif [ -n "${RUSTERISK_EXTERNAL_ADDRESS:-}${AMI_BIND:-}${WS_BIND:-}" ]; then
        error "Ignoring $1. It is for tests, and this is set up as a real site"
    elif ! matches '[1-9][0-9]{0,4}' "$4" || [ "$4" -gt "$3" ]; then
        error "Ignoring $1. It must be from 1 to $3, not: $4"
    else
        log "WARNING: $1 is set, so $2 is $4. Use it only for tests" >&2
        echo "$2 = $4" >> "$RUN/test_globals.conf"
    fi
}

set_test_times() {
    : > "$RUN/test_globals.conf"
    test_time RUSTERISK_TEST_RING_SECONDS RING_SECONDS 30 "${RUSTERISK_TEST_RING_SECONDS:-}"
    test_time RUSTERISK_TEST_MAX_CALL_SECONDS MAX_CALL_SECONDS 14400 "${RUSTERISK_TEST_MAX_CALL_SECONDS:-}"
}

# --- AMI ---

# Sets ami_bind, and host_network if this is not the setup in compose.yaml.
find_ami_address() {
    host_network=${AMI_BIND:-}${WS_BIND:-}
    ami_bind=${AMI_BIND:-}
    tries=0
    while [ -z "$ami_bind" ] && [ "$tries" -lt 3 ]; do
        for address in $(lookup asterisk-control); do
            ! is_ours "$address" || ami_bind=$address
        done
        tries=$((tries + 1))
        [ -n "$ami_bind" ] || sleep 1
    done
    if [ -z "$ami_bind" ]; then
        host_network=yes
        error "There is no address for AMI. Attach the control network, or set AMI_BIND"
    elif usable AMI_BIND "$ami_bind"; then
        return
    fi
    error "AMI will listen on 127.0.0.1, where the server cannot reach it. Calls still work"
    ami_bind=127.0.0.1
}

set_ami() {
    find_ami_address
    network=$(network_of "$ami_bind")
    log "AMI will listen on $ami_bind, for this network only: $network"
    echo "bindaddr = $ami_bind" > "$RUN/ami_bind.conf"
    # Added to the user that the server generates. The server cannot know the
    # network.
    cat > "$RUN/ami_permit.conf" <<CONF
[rusterisk](+)
deny = 0.0.0.0/0
permit = $network
CONF
}

# --- WebSocket ---

set_websocket() {
    ws_bind=${WS_BIND:-}
    if [ -z "$ws_bind" ] && [ -z "$host_network" ]; then
        # In compose.yaml: the network that phones are on.
        ws_bind=${main_address:-$(addresses | tr ' ' '\n' | grep -Fvx "$ami_bind" | head -n 1)}
    fi
    if [ -z "$ws_bind" ]; then
        error "There is no address for port 8088. Set WS_BIND"
    fi
    if [ -z "$ws_bind" ] || ! usable WS_BIND "$ws_bind"; then
        error "Port 8088 will listen on 127.0.0.1, where mobile phones cannot reach it. Other phones still work"
        ws_bind=127.0.0.1
    fi

    permit=$(networks WS_PERMIT "${WS_PERMIT:-}")
    if [ -z "$permit" ] && [ -z "$host_network" ]; then
        permit=$(network_of "$ws_bind")
    elif [ -z "$permit" ]; then
        permit=127.0.0.1/32
    fi
    log "WebSocket will listen on $ws_bind, for these networks only: $permit"
    {
        echo "bindaddr = $ws_bind"
        # Every path, not "/ws". Asterisk compares this one with capitals and
        # the real one without, so "/WS" would get past it.
        echo "[/]"
        echo "type = restriction"
        echo "deny = 0.0.0.0/0"
        for net in $permit; do
            echo "permit = $net"
        done
    } > "$RUN/http_bind.conf"
}

# --- Public address and local networks ---

# A full disk must not empty the saved copy, or stop anything.
save_address() {
    if ! { echo "$1" > "$SAVED_ADDRESS.new" && mv -f "$SAVED_ADDRESS.new" "$SAVED_ADDRESS"; } 2> /dev/null; then
        log "WARNING: Could not save the public address. Is the disk full?" >&2
    fi
}

# Print the address of a name. DNS may be down, for example when the router is
# still starting after a power cut. Then use the last known address, because
# phones inside the site are waiting.
resolve_external() {
    for _ in 1 2 3; do
        address=$(lookup "$1" | head -n 1)
        if matches "$IPV4" "$address"; then
            save_address "$1 $address"
            echo "$address"
            return
        fi
        [ ! -r "$SAVED_ADDRESS" ] || address=$(awk -v name="$1" '$1 == name { print $2 }' "$SAVED_ADDRESS")
        if matches "$IPV4" "$address"; then
            log "WARNING: $1 does not resolve. Using its last known address" >&2
            echo "$address"
            return
        fi
        sleep 1
    done
    error "$1 does not resolve"
}

# Print the public address, or nothing if there is none that can be used.
external_address() {
    external=$1
    if ! matches "$IPV4" "$external"; then
        if [ "${#external}" -gt 253 ] || ! matches "($LABEL\.)+[A-Za-z]([A-Za-z0-9-]{0,61}[A-Za-z0-9])?" "$external"; then
            error "RUSTERISK_EXTERNAL_ADDRESS must be one IPv4 address or name, not: $external"
            return
        fi
        external=$(resolve_external "$external")
    fi
    case "$external" in
        0.* | 127.*) error "RUSTERISK_EXTERNAL_ADDRESS cannot be $external" ;;
        *) echo "$external" ;;
    esac
}

set_public_address() {
    : > "$RUN/pjsip_nat.conf"
    echo "ice_deny = $ami_bind/32" > "$RUN/rtp_ice.conf"
    [ -n "${RUSTERISK_EXTERNAL_ADDRESS:-}" ] || return 0

    external=
    if [ -n "$main_address" ]; then
        external=$(external_address "$RUSTERISK_EXTERNAL_ADDRESS")
    else
        error "This machine has no route to the internet"
    fi
    if [ -z "$external" ]; then
        error "Phones outside the site will have no audio until this is put right and the container is restarted. Phones inside still work"
        return
    fi
    ! is_private "$external" || log "WARNING: $external is a private address" >&2

    local_nets=$(networks RUSTERISK_LOCAL_NETS "${RUSTERISK_LOCAL_NETS:-}")
    [ -n "$local_nets" ] || local_nets=$(network_of "$main_address")
    log "Phones will use $external, except in these networks: $local_nets"
    {
        echo "external_media_address = $external"
        echo "external_signaling_address = $external"
        # Asterisk replaces only addresses that are in a local network, and that
        # includes its own.
        for net in "$main_address/32" $local_nets; do
            echo "local_net = $net"
        done
    } > "$RUN/pjsip_nat.conf"
    {
        echo "[ice_host_candidates]"
        echo "$main_address => $external,include_local_address"
    } >> "$RUN/rtp_ice.conf"
}

# --- Generated files ---

missing_files() {
    for name in manager_users.conf pjsip_devices.conf directory.conf; do
        [ -r "$GENERATED/$name" ] || printf ' %s' "$name"
    done
}

wait_for_files() {
    waited=0
    while missing=$(missing_files) && [ -n "$missing" ]; do
        if [ $((waited % 30)) -eq 0 ]; then
            log "Waiting for the server to write:$missing"
        fi
        sleep 1
        waited=$((waited + 1))
    done
}

# --- While Asterisk runs ---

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
            error "SIP is not running. Is another program using UDP port 5060? Stopping, so that the container can be restarted"
            # Asterisk took over the process ID of this script.
            kill -TERM $$
            return 0
            ;;
        *) log "WARNING: Could not check whether SIP is running" >&2 ;;
    esac
    asterisk -rx 'http show status' | grep -q 'Bound to' \
        || error "Mobile phones cannot connect. Is another program using TCP port 8088?"
}

is_full() {
    [ "$(stat -c %s "$1" 2> /dev/null || echo 0)" -ge "$RECORDS_SIZE" ]
}

# Start a new file of call records when the current one is full, and drop the
# oldest. Asterisk opens the file again for every record, so it can be renamed.
# Attempts to call emergency numbers are also copied to Emergency.csv, which
# fills far more slowly and so goes back much further.
rotate_records() {
    records=$SPOOL/log/cdr-csv
    is_full "$records/Master.csv" || return 0
    n=$RECORDS_KEPT
    while [ "$n" -gt 1 ]; do
        [ ! -f "$records/Master.csv.$((n - 1))" ] \
            || mv -f "$records/Master.csv.$((n - 1))" "$records/Master.csv.$n"
        n=$((n - 1))
    done
    mv -f "$records/Master.csv" "$records/Master.csv.1"
    # So that the file is not missing until the next call.
    : >> "$records/Master.csv"
    # The dialplan marks these in the first field. After a power cut the file can
    # hold NUL bytes, and without -a grep would then take it for a binary file.
    grep -a '^"emergency-' "$records/Master.csv.1" >> "$records/Emergency.csv" || true
    ! is_full "$records/Emergency.csv" || mv -f "$records/Emergency.csv" "$records/Emergency.csv.1"
}

watch_records() {
    while sleep 60; do
        rotate_records || log "WARNING: Could not start a new file of call records" >&2
    done
}

# Everything that depends on the settings. It must always finish.
configure() {
    set_timezone
    set_test_times
    find_main_address
    set_ami
    set_websocket
    set_public_address
}

main() {
    # This shell is process 1, which ignores signals it does not handle.
    trap 'log "Stopped before Asterisk started"; exit 143' TERM INT
    configure
    wait_for_files
    mkdir -p "$SPOOL/log/cdr-csv" "$SPOOL/voicemail" "$SPOOL/tmp" \
        || error "Call records and voicemail cannot be saved. Is the disk full?"
    check_ports &
    watch_records &
    # exec, so that Asterisk gets the stop signal itself.
    exec /usr/sbin/asterisk -f -C /etc/asterisk/asterisk.conf "$@"
}

# The tests read this file for its functions, under another name.
case "$0" in
    *docker-entrypoint.sh) main "$@" ;;
esac
