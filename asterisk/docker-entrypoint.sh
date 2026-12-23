#!/bin/sh
# Wait for the generated files, bind AMI to the control network, start Asterisk.
#
# AMI_BIND  IPv4 address for AMI. By default it is the address of
#           "asterisk-control". Set it when using host networking.
set -eu
umask 027

GENERATED=/etc/asterisk/generated
RUN=/run/asterisk
SPOOL=/var/spool/asterisk

log() {
    echo "entrypoint: $*"
}

fail() {
    log "ERROR: $*" >&2
    exit 1
}

# This shell is process 1, which ignores signals it does not handle.
trap 'log "Stopped before Asterisk started"; exit 143' TERM INT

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

# One plain IPv4 address, so nothing else can get into the config file.
if [ "$(echo "$ami_bind" | wc -l)" -ne 1 ] \
    || ! echo "$ami_bind" | grep -Eqx '([0-9]{1,3}\.){3}[0-9]{1,3}'; then
    fail "The AMI address must be a single IPv4 address, not: $ami_bind"
fi

# Asterisk only logs an error if it cannot bind, and then runs without AMI.
case "$ami_bind" in
    0.*) fail "AMI must not listen on every address" ;;
    127.*) ;;
    *)
        case " $(hostname -I) " in
            *" $ami_bind "*) ;;
            *) fail "$ami_bind is not an address of this container" ;;
        esac
        ;;
esac

log "AMI will listen on $ami_bind only"
echo "bindaddr = $ami_bind" > "$RUN/ami_bind.conf"
echo "ice_deny = $ami_bind/32" > "$RUN/rtp_ice.conf"

# --- Start ---

mkdir -p "$SPOOL/log/cdr-csv" "$SPOOL/voicemail" "$SPOOL/tmp"

# exec, so that Asterisk gets the stop signal itself.
exec /usr/sbin/asterisk -f -C /etc/asterisk/asterisk.conf "$@"
