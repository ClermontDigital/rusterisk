#!/bin/sh
# Test entrypoint.sh, and that nginx accepts the configuration that it writes.
#
#   tests/entrypoint.sh <entrypoint.sh>
#
# The image build runs this, in the stage "test" of the Dockerfile. nginx only
# reads the configuration here. tests/production.sh tests what it does with it.
#
# shellcheck disable=SC2016
set -eu
script=$1
work=$(mktemp -d)
trap 'rm -r "$work"' EXIT
failed=0

# Instead of starting nginx, write down how it would be started, and let the real
# one check the configuration.
mkdir "$work/bin"
cat > "$work/bin/nginx" << STUB
#!/bin/sh
case " \$* " in *" -t "*) exec /usr/sbin/nginx "\$@" ;; esac
echo "\$*" > $work/started
echo /sockets/*/*.sock > $work/sockets
exec /usr/sbin/nginx -t "\$@"
STUB
chmod +x "$work/bin/nginx"
PATH=$work/bin:$PATH

make_certificate() {   # NAME
    openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -days 2 -subj "/CN=$1" \
        -keyout "$work/$1.key" -out "$work/$1.crt" 2> /dev/null
}
make_certificate ours
make_certificate other

# --- Checks ---

# start NAME: begin a case with good settings and nothing left from the last one.
start() {
    name=$1
    rm -rf /run/proxy/* /certificate/* /sockets/ami/* /sockets/ws/* /data/acme "$work/started"
    export RUSTERISK_NAME=pbx.example RUSTERISK_SERVER=172.30.77.3:8080
    unset RUSTERISK_CERTIFICATE RUSTERISK_PHONES_PER_ADDRESS RUSTERISK_ACME_URL
}

wrong() {
    echo "FAILED: $name: $1"
    sed 's/^/    /' "$work/log"
    failed=1
}

works() {   # ROLE CONFIGURATION
    "$script" "$1" > "$work/log" 2>&1 < /dev/null || wrong "stopped with $?"
    [ "$(cat "$work/started" 2> /dev/null)" = "-e stderr -c /etc/nginx/$2 -g daemon off;" ] \
        || wrong "nginx was started with: $(cat "$work/started" 2> /dev/null)"
}

# refused WORDS: it stops before nginx starts, and says these words.
refused() {
    ! "$script" "${role:-proxy}" > "$work/log" 2>&1 < /dev/null || wrong "should stop"
    [ ! -e "$work/started" ] || wrong "should not start nginx"
    grep -q -e "ERROR: .*$1" "$work/log" || wrong "should say: $1"
}

# file FILE LINE...: the file holds exactly these lines.
file() {
    f=/run/proxy/$1
    shift
    printf '%s\n' "$@" | cmp -s - "$f" || wrong "$f is: $(cat "$f")"
}

# --- Certificates from Let's Encrypt ---

site_automatic() {
    file site.conf "server_name $1;" "acme_certificate authority;" 'ssl_certificate $acme_certificate;' \
        'ssl_certificate_key $acme_certificate_key;' "ssl_certificate_cache max=2;"
}
http_automatic() {
    file http.conf "upstream server { server 172.30.77.3:8080; }" "acme_issuer authority {" "    uri $1;" \
        "    challenge tls-alpn-01;" "    state_path /data/acme;" "    accept_terms_of_service;" "}"
}

start "only what is needed"
works proxy nginx.conf
site_automatic pbx.example
http_automatic https://acme-v02.api.letsencrypt.org/directory
file phones.conf "limit_conn phones 100;" "limit_req zone=new_phones burst=100 nodelay;"

# As compose.production.yaml gives them when site.env does not have them.
start "empty settings"
export RUSTERISK_CERTIFICATE='' RUSTERISK_PHONES_PER_ADDRESS='' RUSTERISK_ACME_URL=''
works proxy nginx.conf
site_automatic pbx.example

start "every setting"
export RUSTERISK_NAME=pbx-1.head-office.example.com RUSTERISK_CERTIFICATE=automatic \
    RUSTERISK_PHONES_PER_ADDRESS=800 RUSTERISK_ACME_URL=https://acme-staging-v02.api.letsencrypt.org:443/a_b/dir
works proxy nginx.conf
site_automatic pbx-1.head-office.example.com
http_automatic https://acme-staging-v02.api.letsencrypt.org:443/a_b/dir
file phones.conf "limit_conn phones 800;" "limit_req zone=new_phones burst=800 nodelay;"

long=$(printf '%063d' 0 | tr 0 a)
start "the longest name"
export RUSTERISK_NAME="$long.$long.$long.${long%aa}"
works proxy nginx.conf
site_automatic "$RUSTERISK_NAME"

# --- Settings that must not reach nginx ---

for value in "" pbx PBX.example Pbx.example "pbx.example;" "pbx.example other.example" "*.example" ".example" pbx..example \
    -pbx.example pbx-.example pbx.example. 192.0.2.1 'pbx.$host' "a$long.example" "$long.$long.$long.$long" \
    "pbx.example
return 200"; do
    start "RUSTERISK_NAME=$value"
    export RUSTERISK_NAME="$value"
    refused "RUSTERISK_NAME must be"
done

for value in 0 801 1000 00 -1 1.5 ten "5; deny all" "5
6"; do
    start "RUSTERISK_PHONES_PER_ADDRESS=$value"
    export RUSTERISK_PHONES_PER_ADDRESS="$value"
    refused "RUSTERISK_PHONES_PER_ADDRESS must be"
done

for value in "" server:8080 172.30.77.3 "172.30.77.3:8080; }" "172.30.77.3:8080
x"; do
    start "RUSTERISK_SERVER=$value"
    export RUSTERISK_SERVER="$value"
    refused "RUSTERISK_SERVER must be"
done

for value in http://authority.example/dir authority.example 'https://authority.example/$host' \
    "https://authority.example/dir; ssl_verify off" "https://authority.example/dir
}" "https://name@authority.example/"; do
    start "RUSTERISK_ACME_URL=$value"
    export RUSTERISK_ACME_URL="$value"
    refused "RUSTERISK_ACME_URL is not"
done

start "an unknown kind of certificate"
export RUSTERISK_CERTIFICATE=none
refused "RUSTERISK_CERTIFICATE must be"

# --- A certificate that the site brings ---

bring() {   # CERTIFICATE KEY
    start "$3"
    export RUSTERISK_CERTIFICATE=own
    cp "$1" /certificate/fullchain.pem
    cp "$2" /certificate/key.pem
}

bring "$work/ours.crt" "$work/ours.key" "own certificate"
works proxy nginx.conf
file site.conf "server_name pbx.example;" 'ssl_certificate $certificate_folder/fullchain.pem;' \
    'ssl_certificate_key $certificate_folder/key.pem;' "ssl_certificate_cache max=2 valid=10m inactive=1h;"
file http.conf "upstream server { server 172.30.77.3:8080; }" 'map $scheme $certificate_folder { default /certificate; }'
[ "$(echo /run/proxy/try.*)" = "/run/proxy/try.*" ] || wrong "left behind: $(echo /run/proxy/try.*)"

bring "$work/ours.crt" "$work/other.key" "the key of another certificate"
refused "do not belong together"

bring "$work/other.crt" /dev/null "an empty key"
refused "do not work"

echo "not a certificate" > "$work/text"
bring "$work/text" "$work/ours.key" "a certificate that is none"
refused "do not work"

bring "$work/ours.crt" "$work/ours.key" "no certificate"
rm /certificate/fullchain.pem
refused "fullchain.pem is not in /etc/rusterisk/certificate"

bring "$work/ours.crt" "$work/ours.key" "a key that only root can read"
chmod 000 /certificate/key.pem
refused "key.pem is not in .*, or user 10003 cannot read it"

# --- The relay ---

start "relay after it was killed"
unset RUSTERISK_NAME RUSTERISK_SERVER
for socket in /sockets/ami/ami.sock /sockets/ws/ws.sock; do : > "$socket"; done
works relay relay.conf
[ "$(cat "$work/sockets")" = "/sockets/*/*.sock" ] || wrong "still there when nginx starts: $(cat "$work/sockets")"

start "no role"
role=" "
refused "Say proxy or relay"

[ "$failed" -eq 0 ] && echo "entrypoint: passed"
exit "$failed"
