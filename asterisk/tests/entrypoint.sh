#!/bin/sh
# Test docker-entrypoint.sh without starting Asterisk.
#
#   tests/entrypoint.sh <docker-entrypoint.sh>
#
# The image build runs this. To run it by hand:
#
#   docker run --rm --network none -v "$PWD/asterisk:/src:ro" \
#     --entrypoint /src/tests/entrypoint.sh <image> /src/docker-entrypoint.sh
#
# Each case is a pretend machine: its addresses, routes and DNS.
#
# Cases run in subshells, and call or set things that the entrypoint defines:
# shellcheck disable=SC2030,SC2031,SC2034,SC2317,SC2329
set -eu
script=$1
work=$(mktemp -d)
trap 'rm -r "$work"' EXIT
failed=0

# shellcheck source=/dev/null
. "$script"

RUN=$work/run
SPOOL=$work/spool
SAVED_ADDRESS=$work/saved
ROUTES=$work/routes
INTERFACES=$work/interfaces
mkdir -p "$INTERFACES/eth0" "$INTERFACES/docker0/bridge" "$INTERFACES/br-server/bridge" "$INTERFACES/br-proxy/bridge"

# --- The pretend machine ---

addresses() { echo "$ADDRESSES"; }
default_address() { echo "$DEFAULT"; }
lookup() {
    case "$1" in
        asterisk-control) echo "$CONTROL" ;;
        *) echo "$DNS" ;;
    esac
}
sleep() { echo "$1" >> "$work/slept"; }

# routes INTERFACE NETWORK MASK ...: networks this machine is on, in the kernel's format.
routes() {
    echo "Iface Destination Gateway Flags RefCnt Use Metric Mask MTU Window IRTT"
    while [ $# -gt 0 ]; do
        perl -MSocket -e 'printf "%s %08X 00000000 0001 0 0 0 %08X 0 0 0\n",
            shift, map { unpack "L", inet_aton($_) } @ARGV' "$1" "$2" "$3"
        shift 3
    done
}

# As in compose.yaml: phones on 172.19, the server on 172.20.
bridge() {
    ADDRESSES="172.19.0.2 172.20.0.2 "
    DEFAULT=172.19.0.2
    CONTROL=172.20.0.2
    DNS=
    routes eth0 172.19.0.0 255.255.0.0 eth1 172.20.0.0 255.255.0.0 > "$ROUTES"
}

# Host networking: an office network, and Docker bridges for the server and proxy.
host() {
    ADDRESSES="192.168.1.10 172.17.0.1 172.30.0.1 172.31.0.1 "
    DEFAULT=192.168.1.10
    CONTROL=
    DNS=
    routes eth0 192.168.1.0 255.255.255.0 docker0 172.17.0.0 255.255.0.0 \
        br-server 172.30.0.0 255.255.255.0 br-proxy 172.31.0.0 255.255.255.0 > "$ROUTES"
}

# --- Checks ---

# start NAME: begin a case with no settings and nothing left from the last one.
start() {
    name=$1
    rm -rf "$RUN" "$SPOOL" "$SAVED_ADDRESS" "$SAVED_ADDRESS.new" "$work/slept"
    mkdir -p "$RUN" "$SPOOL/log/cdr-csv"
    unset AMI_BIND WS_BIND WS_PERMIT RUSTERISK_EXTERNAL_ADDRESS RUSTERISK_LOCAL_NETS \
        RUSTERISK_TIMEZONE RUSTERISK_TEST_RING_SECONDS RUSTERISK_TEST_MAX_CALL_SECONDS
}

wrong() {
    echo "FAILED: $name: $1"
    sed 's/^/    /' "$work/log"
    failed=1
}

# Run the case. In the background, because "configure || ..." would turn off
# set -e, and the entrypoint runs with it.
run() {
    status=0
    (configure) > "$work/log" 2>&1 &
    wait $! || status=$?
    [ "$status" -eq 0 ] || wrong "stopped with $status, so there would be no phones"
}

# file FILE LINE...: the file holds exactly these lines, in any order.
file() {
    f=$RUN/$1
    shift
    printf '%s\n' "$@" | sort > "$work/want"
    sort "$f" 2> /dev/null | cmp -s - "$work/want" \
        || wrong "${f##*/} should be: $(tr '\n' '|' < "$work/want") but is: $(sort "$f" | tr '\n' '|')"
}
ami() { file ami_bind.conf "bindaddr = $1"; file ami_permit.conf "[rusterisk](+)" "deny = 0.0.0.0/0" "permit = $2"; }
websocket() {
    bind=$1
    shift
    for net in "$@"; do
        set -- "$@" "permit = $net"
        shift
    done
    file http_bind.conf "bindaddr = $bind" "[/]" "type = restriction" "deny = 0.0.0.0/0" "$@"
}
empty() { [ -f "$RUN/$1" ] && [ ! -s "$RUN/$1" ] || wrong "$1 should be empty"; }
says() { grep -q -e "$1" "$work/log" || wrong "should say: $1"; }
quiet() { ! grep -q -e "ERROR" -e "WARNING" "$work/log" || wrong "should report no error"; }

# --- compose.yaml ---

bridge
start "compose.yaml"
run; quiet
ami 172.20.0.2 172.20.0.0/16
websocket 172.19.0.2 172.19.0.0/16
file rtp_ice.conf "ice_deny = 172.20.0.2/32"

start "compose.yaml without a way out"
DEFAULT=
run; quiet
websocket 172.19.0.2 172.19.0.0/16
[ ! -s "$work/slept" ] || wrong "should not wait for a route without a public address"

bridge
start "test times"
RUSTERISK_TEST_RING_SECONDS=3 RUSTERISK_TEST_MAX_CALL_SECONDS=6
run
file test_globals.conf "RING_SECONDS = 3" "MAX_CALL_SECONDS = 6"

for value in 31 0 "5,L(1)" "5
x"; do
    start "test time $value"
    RUSTERISK_TEST_RING_SECONDS=$value
    run; says "ERROR: Ignoring RUSTERISK_TEST_RING_SECONDS"
    empty test_globals.conf
done

# --- Host networking ---

host
start "host networking"
AMI_BIND=172.30.0.1 WS_BIND=172.31.0.1 WS_PERMIT=172.31.0.5/32
run; quiet
ami 172.30.0.1 172.30.0.0/24
websocket 172.31.0.1 172.31.0.5/32

start "no WS_PERMIT"
AMI_BIND=172.30.0.1 WS_BIND=172.31.0.1
run
websocket 172.31.0.1 127.0.0.1/32

start "WS_BIND on the office network"
AMI_BIND=172.30.0.1 WS_BIND=192.168.1.10
run
websocket 192.168.1.10 127.0.0.1/32

start "no WS_BIND"
AMI_BIND=172.30.0.1
run; says "ERROR: There is no address for port 8088"
ami 172.30.0.1 172.30.0.0/24
websocket 127.0.0.1 127.0.0.1/32

start "no settings at all"
run; says "ERROR: There is no address for AMI"
ami 127.0.0.1 127.0.0.0/8
websocket 127.0.0.1 127.0.0.1/32

for value in 8.8.8.8 0.0.0.0 10.9.9.9 192.168.1.10 example.com 172.30.0.1.5 "172.30.0.1
port = 1"; do
    start "AMI_BIND=$value"
    AMI_BIND=$value WS_BIND=172.31.0.1 WS_PERMIT=172.31.0.0/24
    run; says "ERROR: AMI will listen on 127.0.0.1"
    ami 127.0.0.1 127.0.0.0/8
    websocket 172.31.0.1 172.31.0.0/24
done

# Without a route to the internet, nothing says which address phones use.
DEFAULT=
start "AMI_BIND on the office network, no way out"
AMI_BIND=192.168.1.10 WS_BIND=172.31.0.1 WS_PERMIT=172.31.0.5/32
run; says "ERROR: AMI_BIND is 192.168.1.10, which is not this machine's address on a Docker bridge"
ami 127.0.0.1 127.0.0.0/8

start "AMI_BIND on a bridge, no way out"
AMI_BIND=172.30.0.1 WS_BIND=172.31.0.1 WS_PERMIT=172.31.0.5/32
run; quiet
ami 172.30.0.1 172.30.0.0/24
host

start "AMI_BIND on this machine only"
AMI_BIND=127.0.0.1 WS_BIND=172.31.0.1 WS_PERMIT=172.31.0.5/32
run; quiet
ami 127.0.0.1 127.0.0.0/8

for value in 8.8.8.8 0.0.0.0 10.9.9.9 example.com "172.31.0.1
[x]"; do
    start "WS_BIND=$value"
    AMI_BIND=172.30.0.1 WS_BIND=$value
    run; says "ERROR: Port 8088 will listen on 127.0.0.1"
    ami 172.30.0.1 172.30.0.0/24
    websocket 127.0.0.1 127.0.0.1/32
done

start "WS_PERMIT with a mistake"
AMI_BIND=172.30.0.1 WS_BIND=172.31.0.1 WS_PERMIT="0.0.0.0/0, 172.31.0.0/24"
run; says "ERROR: Ignoring part of WS_PERMIT"
websocket 172.31.0.1 172.31.0.0/24

for setting in AMI_BIND=172.30.0.1 WS_BIND=172.31.0.1 RUSTERISK_EXTERNAL_ADDRESS=203.0.113.9; do
    start "test times with $setting"
    export "${setting?}"
    RUSTERISK_TEST_MAX_CALL_SECONDS=6
    run; says "ERROR: Ignoring RUSTERISK_TEST_MAX_CALL_SECONDS"
    empty test_globals.conf
done

# --- Public address ---

nat() {
    address=$1
    shift
    for net in "$@"; do
        set -- "$@" "local_net = $net"
        shift
    done
    file pjsip_nat.conf "external_media_address = $address" "external_signaling_address = $address" "$@"
    file rtp_ice.conf "ice_deny = 172.30.0.1/32" "[ice_host_candidates]" \
        "192.168.1.10 => $address,include_local_address"
}
site() {
    start "$1"
    AMI_BIND=172.30.0.1 WS_BIND=172.31.0.1 WS_PERMIT=172.31.0.5/32
    RUSTERISK_EXTERNAL_ADDRESS=$2
}

site "public address, no local networks" 203.0.113.9
run; quiet
nat 203.0.113.9 192.168.1.10/32 192.168.1.0/24

site "public address and local networks" 203.0.113.9
RUSTERISK_LOCAL_NETS=192.168.0.0/16,10.8.0.0/24
run; quiet
nat 203.0.113.9 192.168.1.10/32 192.168.0.0/16 10.8.0.0/24

site "no usable local network" 203.0.113.9
RUSTERISK_LOCAL_NETS=office
run; says "ERROR: Ignoring part of RUSTERISK_LOCAL_NETS"
nat 203.0.113.9 192.168.1.10/32 192.168.1.0/24

for value in 999.1.1.1 127.0.0.1 2001:db8::1 "1.2.3.4
bind = 0.0.0.0"; do
    site "public address $value" "$value"
    run; says "ERROR: RUSTERISK_EXTERNAL_ADDRESS"
    empty pjsip_nat.conf
done

site "after a power cut, no route" 203.0.113.9
DEFAULT=
run; says "ERROR: This machine has no route to the internet"
empty pjsip_nat.conf
[ "$(wc -l < "$work/slept")" -eq 14 ] || wrong "should wait for a route, but not for long"

site "after a power cut, the route comes up" 203.0.113.9
default_address() { [ "$(wc -l < "$work/slept" 2> /dev/null || echo 0)" -lt 3 ] || echo 192.168.1.10; }
run; quiet
nat 203.0.113.9 192.168.1.10/32 192.168.1.0/24
default_address() { echo "$DEFAULT"; }
host

site "name" pbx.example.com
DNS=203.0.113.9
run; quiet
nat 203.0.113.9 192.168.1.10/32 192.168.1.0/24
[ "$(cat "$SAVED_ADDRESS")" = "pbx.example.com 203.0.113.9" ] || wrong "should save the address"

site "name, DNS down" pbx.example.com
echo "pbx.example.com 203.0.113.8" > "$SAVED_ADDRESS"
DNS=
run; says "WARNING: pbx.example.com does not resolve"
nat 203.0.113.8 192.168.1.10/32 192.168.1.0/24
[ ! -s "$work/slept" ] || wrong "should use the saved address at once"

site "another name, DNS down" pbx.example.net
echo "pbx.example.com 203.0.113.8" > "$SAVED_ADDRESS"
run; says "ERROR: pbx.example.net does not resolve"
empty pjsip_nat.conf

site "name, disk full" pbx.example.com
echo "pbx.example.com 203.0.113.8" > "$SAVED_ADDRESS"
ln -s /dev/full "$SAVED_ADDRESS.new"
DNS=203.0.113.9
run; says "WARNING: Could not save the public address"
nat 203.0.113.9 192.168.1.10/32 192.168.1.0/24
[ "$(cat "$SAVED_ADDRESS")" = "pbx.example.com 203.0.113.8" ] || wrong "should keep the saved address"

# --- Time zone ---

bridge
for value in Australia/Brisbane UTC; do
    start "time zone $value"
    RUSTERISK_TIMEZONE=$value
    run; quiet
    [ "$(readlink "$RUN/localtime")" = "/usr/share/zoneinfo/$value" ] || wrong "wrong time zone"
done
for value in Mars/Base ../../etc/passwd; do
    start "time zone $value"
    RUSTERISK_TIMEZONE=$value
    run; says "ERROR: Using UTC"
    [ "$(readlink "$RUN/localtime")" = /usr/share/zoneinfo/UTC ] || wrong "should use UTC"
done

# --- Call records ---

start "call records"
: > "$work/log"
RECORDS_SIZE=150
RECORDS_KEPT=3
records=$SPOOL/log/cdr-csv
for day in 1 2 3 4 5 6; do
    {
        printf '"","101","102","extensions","day %s, long enough to fill a file"\n' "$day" "$day" "$day"
        # As after a power cut.
        [ "$day" -ne 1 ] || printf '\000\000\n'
        [ "$day" -ne 1 ] || printf '"emergency-000","101","000","from-device","day 1"\n"","101","102","","emergency-000"\n'
    } >> "$records/Master.csv"
    rotate_records
done
[ -f "$records/Master.csv" ] || wrong "should leave a new, empty file"
printf '"","1","2"\n' > "$records/Master.csv"
rotate_records
[ "$(cat "$records/Emergency.csv")" = '"emergency-000","101","000","from-device","day 1"' ] \
    || wrong "should keep the emergency call: $(cat "$records/Emergency.csv")"
[ "$(cat "$records/Master.csv")" = '"","1","2"' ] || wrong "should leave a small file alone"
[ "$(cd "$records" && echo *)" = "Emergency.csv Master.csv Master.csv.1 Master.csv.2 Master.csv.3" ] \
    || wrong "should keep 3 old files: $(cd "$records" && echo *)"
grep -q "day 6" "$records/Master.csv.1" || wrong "should keep the newest"
grep -q "day 4" "$records/Master.csv.3" || wrong "should drop the oldest"

[ "$failed" -eq 0 ] && echo "entrypoint: passed"
exit "$failed"
