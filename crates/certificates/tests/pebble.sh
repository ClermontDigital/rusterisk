#!/usr/bin/env bash
# The two images together with an authority: the program orders a certificate from Pebble, which is
# Let's Encrypt's own stand-in for tests, and the front for pages shows the proof and then the
# certificate. All files have the owners and rights that an installed machine gives them.
#
# Needs Docker, jq, openssl and sudo, and takes about three minutes. It asks nobody outside this
# machine but the registry with the image of Pebble.
#
#   docker build --file crates/front/Dockerfile --target web --tag web-to-try .
#   docker build --file crates/certificates/Dockerfile --tag certificates-to-try .
#   crates/certificates/tests/pebble.sh web-to-try certificates-to-try
set -euo pipefail

web=$1
certificates=$2
# 2.10.3. To update it, change the number and the digest together.
pebble=ghcr.io/letsencrypt/pebble@sha256:0c81f05db371f436c97fb894bd6d2ab8fc9c8e2ce40f8bef8a8e15941bcd75ef
name=pbx.example
# Pebble itself has this one too, and nobody listens there where a front would.
nobody=nobody.example
# A certificate lives for so many seconds. A third of it is long enough to look at it, and the rest
# is long enough for the next order.
life=180

work=$(mktemp -d)
network=certificates-$$
all=("pebble-$$" "web-$$" "orders-$$")
clean_up() {
  docker rm --force "${all[@]}" > "$work/removed" 2>&1 || true
  docker network rm "$network" > "$work/removed" 2>&1 || true
  sudo rm -rf "$work"
}
trap clean_up EXIT

fail() {
  echo "::error::$*"
  for one in "${all[@]}"; do
    echo "== $one"
    docker logs "$one" 2>&1 | tail -n 60 || true
  done
  exit 1
}
is() { [ "$2" = "$3" ] || fail "$1: $2, and not $3"; }
until_so() {
  local what=$1 tries=0
  shift
  until "$@"; do
    tries=$((tries + 1))
    [ "$tries" -lt 120 ] || fail "it does not happen: $what"
    sleep 0.5
  done
}
# Reads all of it. If `grep` ended with the first match, `docker logs` would fail.
has_said() { docker logs "$1" 2>&1 | grep --fixed-strings "$2" > "$work/found"; }
is_there() { sudo test -e "$work/$1"; }
files() { sudo ls "$work/tls/web" | xargs; }
rights() { sudo stat --format '%a %u:%g' "$work/$1"; }
orders() { docker logs "pebble-$$" 2>&1 | grep --count 'Added order' || true; }
tries() { sudo jq .web.tries "$work/certificates-state/state.json"; }
serial() { sudo cat "$work/tls/web/$1" | openssl x509 -noout -serial; }
shown() {
  openssl s_client -connect "$at" -servername "$name" -alpn http/1.1 < /dev/null 2> "$work/tls-said" |
    openssl x509 -noout -serial 2>> "$work/tls-said" || true
}
shows_the_new_one() { [ "$(shown)" = "$(serial current.pem)" ]; }

# As compose.yaml starts it, but for its authority.
start() {
  docker rm --force "orders-$$" > "$work/removed" 2>&1 || true
  docker run --detach --name "orders-$$" --network "$network" \
    --read-only --cap-drop ALL --security-opt no-new-privileges:true \
    --env "RUSTERISK_NAME=$1" \
    --env RUSTERISK_TEST_DIRECTORY=https://pebble:14000/dir \
    --env RUSTERISK_TEST_ROOTS=/roots.pem \
    --volume "$work/roots.pem:/roots.pem:ro" \
    --volume "$work/tls/web:/tls/web" \
    --volume "$work/certificates:/certificates" \
    --volume "$work/certificates-state:/certificates-state" \
    "$certificates" > "$work/started"
}

echo "What is in the image"
config=$(docker image inspect "$certificates" |
  jq --compact-output '.[0].Config | [.User, .Entrypoint, .ExposedPorts, .Healthcheck]')
is "the image" "$config" '["10005:10005",["/rusterisk-certificates"],null,null]'
docker create --name "orders-$$" "$certificates" > "$work/started"
# Docker puts these folders into every container.
held=$(docker export "orders-$$" | tar --list |
  grep --invert-match --extended-regexp '^(\.dockerenv|(dev|etc|proc|sys)/.*)$' | xargs)
is "the files in the image" "$held" rusterisk-certificates

echo "Everything is started"
sudo install -d -o root -g root -m 0755 "$work/tls"
sudo install -d -o 10005 -g 10003 -m 2750 "$work/tls/web"
sudo install -d -o 10005 -g 10005 -m 0700 "$work/certificates"
sudo install -d -o 10005 -g 10005 -m 0755 "$work/certificates-state"
jq --null-input --argjson life "$life" '{pebble: {
  listenAddress: "0.0.0.0:14000",
  certificate: "test/certs/localhost/cert.pem",
  privateKey: "test/certs/localhost/key.pem",
  httpPort: 80,
  tlsPort: 8443,
  retryAfter: {authz: 1, order: 1},
  keyAlgorithm: "ecdsa",
  profiles: {classic: {description: "The one that is asked for", validityPeriod: $life}}
}}' > "$work/pebble.json"
docker network create "$network" > "$work/started"
# It looks at each proof, also when it has seen one for the same name before.
docker run --detach --name "pebble-$$" --network "$network" \
  --network-alias pebble --network-alias "$nobody" \
  --env PEBBLE_VA_NOSLEEP=1 --env PEBBLE_AUTHZREUSE=0 \
  --volume "$work/pebble.json:/pebble.json:ro" "$pebble" \
  -config /pebble.json -strict > "$work/started"
docker cp "pebble-$$:/test/certs/pebble.minica.pem" "$work/roots.pem"
chmod 0644 "$work/roots.pem" "$work/pebble.json"
docker run --detach --name "web-$$" --network "$network" --network-alias "$name" \
  --publish 127.0.0.1::8443 --env "RUSTERISK_NAME=$name" \
  --volume "$work/tls/web:/tls:ro" "$web" > "$work/started"
at=$(docker port "web-$$" 8443/tcp | head -n 1)
until_so "Pebble listens" has_said "pebble-$$" "ACME directory available at"
until_so "the front runs" has_said "web-$$" "there is no certificate to show"

echo "The first certificate"
start "$name"
until_so "it is in use" has_said "orders-$$" "is in use"
born=$SECONDS
until_so "the front shows it" shows_the_new_one
first=$(serial current.pem)
is "the folder of the front" "$(files)" current.pem
is "the rights of the certificate" "$(rights tls/web/current.pem)" "640 10005:10003"
is "the rights of the account" "$(rights certificates/account.pem)" "600 10005:10005"
is "the rights of the state" "$(rights certificates-state/state.json)" "644 10005:10005"
is "the orders without a certificate" "$(tries)" 0

echo "Started again, it makes no other order, not even when one is due"
docker restart "orders-$$" > "$work/started"
sleep $((born + life / 3 + 3 - SECONDS))
docker restart "orders-$$" > "$work/started"
sleep 5
is "the orders" "$(orders)" 1

echo "The next certificate"
sudo rm "$work/certificates-state/state.json"
start "$name"
until_so "it is in use" has_said "orders-$$" "is in use"
is "the orders" "$(orders)" 2
is "the folder of the front" "$(files)" "current.pem previous.pem"
is "the one before" "$(serial previous.pem)" "$first"
[ "$(serial current.pem)" != "$first" ] || fail "the certificate is still the first one"
until_so "the front shows it" shows_the_new_one

echo "Killed in the middle of an order"
docker stop "orders-$$" > "$work/started"
sudo rm "$work/certificates-state/state.json" "$work/tls/web/current.pem"
start "$name"
until_so "there is a proof" is_there tls/web/proof.pem
docker kill "orders-$$" > "$work/started"
is_there tls/web/proof.pem || fail "it was not in the middle of an order"
is "the orders without a certificate" "$(tries)" 1
start "$name"
sleep 5
is "the orders" "$(orders)" 3
is "the folder of the front" "$(files)" previous.pem

echo "A name that is not ours"
start "$nobody"
until_so "the authority says no" has_said "orders-$$" \
  "the authority says no: it did not find our proof on port 443 of the name"
is "the orders" "$(orders)" 4
is "the orders without a certificate" "$(tries)" 1
is "the folder of the front" "$(files)" previous.pem

echo "It ends when it is asked to, and has said no secret"
docker logs "orders-$$" > "$work/log" 2>&1
before=$SECONDS
docker stop "orders-$$" > "$work/started"
[ $((SECONDS - before)) -lt 5 ] || fail "it had to be killed"
is "how it has ended" "$(docker inspect --format '{{.State.ExitCode}}' "orders-$$")" 0
! grep --quiet "PRIVATE" "$work/log" || fail "a key is in the log"
echo "All of it is as it should be."
