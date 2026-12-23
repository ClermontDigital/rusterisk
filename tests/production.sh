#!/usr/bin/env bash
# Test the production setup on a machine that exists only in a container.
#
#   tests/run.sh --keep-images NAME
#   tests/production.sh [--weekly] NAME
#
# The first command builds and tests the images of the server and of Asterisk and
# keeps them under NAME. This one builds the image of the proxy, and tests
# compose.production.yaml with the three. --weekly adds what takes long: waiting
# for a certificate to be renewed.
#
# To look around in the box afterwards, set HOLD to the number of seconds that it
# should stay before it is removed.
#
# One container, "the box", plays the production machine. It has its own Docker,
# a firewall, an office network and an internet, and a test certificate
# authority. tests/production/ is what goes into it. Each line of the result
# starts with PASS or FAIL. After a failure come the last lines of the logs.
#
# Not tested yet, because the script "rusterisk" is not there: update, back,
# backup, restore, all of these with a full disk, and "check". tests/README.md
# has the whole list.
#
# Needs    About 1.5 GB of disk and 1.5 GB of memory, on top of the images. It
#          cannot take more than 3 GB of memory, and does not start with less
#          than 5 GB of free disk. It downloads a few hundred MB.
# Takes    About 6 minutes, and with --weekly up to 5 more.
#
# What it can touch
#   The box is privileged, because Docker, a firewall and network namespaces do
#   not work in it otherwise. A privileged container is not a wall: what runs in
#   it has to be trusted. That is Debian, Docker, Pebble, nginx and this
#   repository. With Docker Desktop the kernel is that of its virtual machine.
#   On Linux it is your own, so use a machine for testing there. On GitHub it
#   runs only on GitHub's own machines, which are thrown away afterwards.
#   - It sees no folder of this machine. What it needs is copied in.
#   - It opens no port on this machine, and is not on its network. It can reach
#     the internet for the downloads, and is cut off before the first check.
#   - Docker's settings on this machine stay as they are.
#
# What it downloads, all of it into the box except the Debian image and nginx
#   Debian and nginx images   Docker Hub, by digest
#   Debian packages           deb.debian.org, signed by Debian
#   Alpine packages           dl-cdn.alpinelinux.org, signed by Alpine
#   Docker                    download.docker.com, signed with the key whose
#                             checksum is in setup.sh. Its fingerprint is
#                             9DC8 5822 9FC7 DD38 854A E2D8 8D81 803C 0EBF CD88
#   Pebble                    github.com/letsencrypt/pebble, by checksum
#
# What stays behind
#   The images under NAME, and what Docker keeps of every build. Nothing else,
#   also after Ctrl-C or a failure. If this script is killed with SIGKILL, or
#   Docker stops, look for what is left with
#     docker ps -a --filter label=rusterisk-production
#   and remove it with "docker rm -fv NAME".
#
# What it cannot show
#   Killing the box is not quite a power cut: data that was not yet on the disk
#   is not lost. And the phone is baresip with a small relay in front, which
#   does what the app must do. It is not the app.
set -euo pipefail
cd "$(dirname "$0")/.."

say() { echo "--- $*"; }
stop() { echo "$*" >&2; exit 1; }

weekly=
if [ "${1:-}" = "--weekly" ]; then
    weekly=$1
    shift
fi
[ $# -eq 1 ] || stop "Usage: tests/production.sh [--weekly] NAME"
[ -z "${GITHUB_ACTIONS:-}" ] || [ "${RUNNER_ENVIRONMENT:-}" = github-hosted ] \
    || stop "The box is privileged, so on GitHub this runs only on GitHub's own machines."

server=rusterisk-test-server:$1
asterisk=rusterisk-test-asterisk:$1
debian=debian:trixie-slim@sha256:faa19aad47c2bab02ff384beff2e98af8a452d6a089015a639b502e123d48979
label=rusterisk-production
# No other container has this name, so removing it by name cannot hit another.
box=$label-$$-$RANDOM
proxy=$label-proxy:$box
free_kb=5000000
pulled=
child=

clean() {
    code=$?
    trap '' INT TERM HUP
    say "Removing the box"
    [ -z "$child" ] || kill "$child" 2> /dev/null || true
    docker rm -fv "$box" > /dev/null 2>&1 || true
    docker image rm "$proxy" > /dev/null 2>&1 || true
    [ -z "$pulled" ] || docker image rm "$debian" > /dev/null 2>&1 || true
    if ! left=$(docker ps -aq --filter "name=^/?$box\$" \
        && docker volume ls -q --filter "label=$box" \
        && docker image ls -q "$proxy") || [ -n "$left" ]; then
        echo "LEFT BEHIND: $box ${left:-(Docker does not answer)}" >&2
        [ "$code" -ne 0 ] || code=1
    fi
    exit "$code"
}

# Waits in a way that Ctrl-C and "kill" can interrupt. Bash would otherwise
# finish the command first, and that can take minutes.
patiently() {
    "$@" < /dev/null &
    child=$!
    code=0
    wait "$child" || code=$?
    child=
    return "$code"
}

in_box() { docker exec "$box" "$@"; }

[ "$(df -Pk . | awk 'NR == 2 { print $4 }')" -gt "$free_kb" ] || stop "This needs 5 GB of free disk."
for image in "$server" "$asterisk"; do
    docker image inspect "$image" > /dev/null 2>&1 \
        || stop "There is no image $image. Make it with: tests/run.sh --keep-images $1"
done
others=$(docker ps -aq --filter "label=$label")
[ -z "$others" ] || stop "Another run is going on, or was killed. See: docker ps -a --filter label=$label"

trap clean EXIT
trap 'exit 130' INT
trap 'exit 143' TERM HUP

# A Mac that falls asleep leaves a gap in every call. This ends by itself with the script.
if command -v caffeinate > /dev/null; then
    caffeinate -i -s -w $$ > /dev/null 2>&1 &
fi

say "Building the proxy"
patiently docker build --quiet --tag "$proxy" proxy

if ! docker image inspect "$debian" > /dev/null 2>&1; then
    pulled=yes
    patiently docker pull -q "$debian"
fi

say "Starting the box, $box"
# Packages go into the container's own layer, so no image or build cache is left.
docker run -d --name "$box" --label "$label" --pull never \
    --privileged --cgroupns private --network bridge \
    --memory 3g --memory-swap 3g --cpus 4 --pids-limit 4096 \
    --tmpfs /run --tmpfs /tmp:exec \
    --mount "type=volume,dst=/var/lib/docker,volume-label=$box" \
    --mount "type=volume,dst=/var/lib/containerd,volume-label=$box" \
    "$debian" sh -c 'until [ -x /boot.sh ]; do sleep 1; done; exec /boot.sh' > /dev/null
# Docker Desktop keeps this on a disk of its own, which can be full as well.
in_box df -Pk /var/lib/docker | awk -v need="$free_kb" 'NR == 2 { exit ($4 < need) }' \
    || stop "Docker's own disk needs 5 GB free."
in_box mkdir -p /box/release/asterisk/config /box/release/server /box/release/proxy
docker cp -q tests/production/. "$box:/box"
docker cp -q tests/calltest "$box:/box/calltest"
for file in compose.production.yaml asterisk/Dockerfile asterisk/config/pjsip.conf server/Dockerfile proxy/Dockerfile; do
    docker cp -q "$file" "$box:/box/release/$file"
done

booted() {
    for _ in $(seq 120); do
        ! in_box test -e /run/booted 2> /dev/null || return 0
        sleep 1
    done
    docker logs --tail 20 "$box" || true
    in_box tail -20 /var/log/dockerd.log || true
    stop "FAIL  The box does not start"
}

bad=
stage() {
    say "$1"
    patiently docker exec -e PYTHONDONTWRITEBYTECODE=1 "$box" \
        ip netns exec internet python3 /box/check.py "$1" "$weekly" || bad=yes
}

say "Setting it up, with downloads"
patiently docker exec "$box" sh /box/setup.sh "$server" "$asterisk" "$proxy"
booted

say "Loading the images"
load() { docker save "$server" "$asterisk" "$proxy" | docker exec -i "$box" docker load -q > /dev/null; }
patiently load
in_box sh -c '/site/compose up --detach --no-build --pull never && touch /site/ready'
stage "no firewall"

# As in docs/INSTALL.md.
in_box sh -ec '
    ufw default deny incoming
    ufw allow from 192.168.50.0/24 to any port 5060 proto udp
    ufw allow 10000:11999/udp
    ufw --force enable
    ufw status | grep -q "Status: active"' > /dev/null || { echo "FAIL  ufw does not start on this kernel"; bad=yes; }
stage "with ufw"

in_box sh -c '
    disk=$(du -smxc / /var/lib/docker /var/lib/containerd 2> /dev/null | tail -n 1 | cut -f 1)
    memory=$(cat /sys/fs/cgroup/memory.peak)
    echo "--- Used $disk MB of disk, and at most $((memory / 1048576)) MB of memory"' || true
docker kill "$box" > /dev/null
docker start "$box" > /dev/null
booted
stage "after a power cut"

if [ -n "${HOLD:-}" ]; then
    say "Waiting $HOLD s. To look inside: docker exec -it $box bash"
    patiently sleep "$HOLD"
fi
[ -z "$bad" ] || stop "NOT ALL PASSED"
echo "ALL PASSED"
