#!/bin/sh
# Start nginx as the TLS proxy or as the relay.
#
#   entrypoint.sh proxy
#   entrypoint.sh relay
#
# For the proxy:
# RUSTERISK_NAME                The one name of the site, such as pbx.example.
# RUSTERISK_SERVER              Address and port of our server.
# RUSTERISK_CERTIFICATE         automatic: from Let's Encrypt. Default.
#                               own: fullchain.pem and key.pem in /certificate.
# RUSTERISK_PHONES_PER_ADDRESS  WebSocket connections from one address, 1 to 800.
#                               Default 100.
# RUSTERISK_ACME_URL            Another authority than Let's Encrypt.
#
# Without a good name and certificate no phone could connect, so a wrong setting
# stops the start, and says why.
#
# Tested by tests/entrypoint.sh, which the image build runs.
set -eu
umask 077

RUN=/run/proxy
SOCKETS=/sockets
CERTIFICATE=/certificate

fail() {
    echo "entrypoint: ERROR: $*" >&2
    exit 1
}

# matches PATTERN VALUE: the value is one line, and all of it matches. These
# values go into nginx's configuration, so nothing else may pass.
matches() {
    [ "$(printf '%s\n' "$2" | wc -l)" -eq 1 ] \
        && printf '%s\n' "$2" | grep -Eqx -e "$1"
}

relay() {
    # A relay that was killed leaves its sockets behind, and nginx does not start
    # while they exist. Only the relay may do this: others can only read here.
    rm -f "$SOCKETS"/*/*.sock
    exec nginx -e stderr -c /etc/nginx/relay.conf -g 'daemon off;'
}

# Certificates from Let's Encrypt. It connects to port 443 to see who has the name.
automatic() {
    url=${RUSTERISK_ACME_URL:-https://acme-v02.api.letsencrypt.org/directory}
    matches 'https://[A-Za-z0-9.-]+(:[0-9]{1,5})?(/[A-Za-z0-9._/-]*)?' "$url" \
        || fail "RUSTERISK_ACME_URL is not an https:// address: $url"
    cat >> "$RUN/http.conf" << CONF
acme_issuer authority {
    uri $url;
    challenge tls-alpn-01;
    state_path /data/acme;
    accept_terms_of_service;
}
CONF
    cat >> "$RUN/site.conf" << 'CONF'
acme_certificate authority;
ssl_certificate $acme_certificate;
ssl_certificate_key $acme_certificate_key;
ssl_certificate_cache max=2;
CONF
}

# A certificate that the site brings. The folder is a variable, because nginx then
# reads the files again every 10 minutes, so new ones need no restart. But it also
# reads them only when someone connects, and says nothing if they are wrong. So try
# them first.
own() {
    for file in fullchain.pem key.pem; do
        [ -r "$CERTIFICATE/$file" ] \
            || fail "$file is not in /etc/rusterisk/certificate, or user $(id -u) cannot read it"
    done
    cat > "$RUN/try.conf" << CONF
pid $RUN/try.pid;
events { }
stream {
    server {
        listen unix:$RUN/try.sock ssl;
        ssl_certificate $CERTIFICATE/fullchain.pem;
        ssl_certificate_key $CERTIFICATE/key.pem;
        return x;
    }
}
CONF
    nginx -e stderr -t -q -c "$RUN/try.conf" \
        || fail "fullchain.pem and key.pem in /etc/rusterisk/certificate do not work, or do not belong together"
    rm -f "$RUN"/try.*

    echo "map \$scheme \$certificate_folder { default $CERTIFICATE; }" >> "$RUN/http.conf"
    cat >> "$RUN/site.conf" << 'CONF'
ssl_certificate $certificate_folder/fullchain.pem;
ssl_certificate_key $certificate_folder/key.pem;
ssl_certificate_cache max=2 valid=10m inactive=1h;
CONF
}

proxy() {
    name=${RUSTERISK_NAME:-}
    if [ "${#name}" -gt 253 ] \
        || ! matches '([a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]([a-z0-9-]{0,61}[a-z0-9])?' "$name"; then
        fail "RUSTERISK_NAME must be a full name such as pbx.example, in small letters, not: $name"
    fi
    server=${RUSTERISK_SERVER:-}
    matches '([0-9]{1,3}\.){3}[0-9]{1,3}:[0-9]{1,5}' "$server" \
        || fail "RUSTERISK_SERVER must be an address and a port, not: $server"
    phones=${RUSTERISK_PHONES_PER_ADDRESS:-100}
    if ! matches '[1-9][0-9]{0,2}' "$phones" || [ "$phones" -gt 800 ]; then
        fail "RUSTERISK_PHONES_PER_ADDRESS must be from 1 to 800, not: $phones"
    fi

    echo "upstream server { server $server; }" > "$RUN/http.conf"
    echo "server_name $name;" > "$RUN/site.conf"
    # After a restart of the proxy, all phones of an office connect at once.
    cat > "$RUN/phones.conf" << CONF
limit_conn phones $phones;
limit_req zone=new_phones burst=$phones nodelay;
CONF
    case ${RUSTERISK_CERTIFICATE:-automatic} in
        automatic) automatic ;;
        own) own ;;
        *) fail "RUSTERISK_CERTIFICATE must be automatic or own, not: $RUSTERISK_CERTIFICATE" ;;
    esac
    # exec, so that nginx gets the stop signal itself.
    exec nginx -e stderr -c /etc/nginx/nginx.conf -g 'daemon off;'
}

case "${1:-}" in
    proxy | relay) "$1" ;;
    *) fail "Say proxy or relay, not: ${1:-}" ;;
esac
