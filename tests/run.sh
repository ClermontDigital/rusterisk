#!/usr/bin/env bash
# Call tests with real softphones. Needs only Docker.
#
#   tests/run.sh             start the engine, place calls, and check what each side hears
#   tests/run.sh --selftest  only prove that the checks of the sound and of the lines work
#   tests/run.sh --server    the engine with a server that comes, goes and makes mistakes
#   tests/run.sh --both      the engine with the real server, and each of them stops and comes back
#   tests/run.sh --disks     the same, with disks that are full, slow, broken or older copies
#   tests/run.sh --hostile   messages that nobody should send, while two phones talk
#   tests/run.sh --faults    an engine that breaks when someone dials *990 to *995
#   tests/run.sh --stand-ins phones that other people have written
#   tests/run.sh --long      100 calls at once, again and again, for LONG_MINUTES (30 of them)
#
# Everything has the number of this run in its name, and nothing is published on this computer. So
# it can run beside a phone system that is in use, and beside other runs. The network of a run has no
# way to any other.
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
run="rusterisk-test-$$"
engine_image="rusterisk-test-engine:$$"
server_image="rusterisk-test-server:$$"
web_image="rusterisk-test-web:$$"
desks_image="rusterisk-test-desks:$$"
phones_image="rusterisk-test-calltest:$$"

# Room for 40 legs. The tests place more calls than that, so a leg that is left behind shows.
sound_ports=10000-10079
ring_seconds=5
longest_call= # in seconds, in place of four hours. For the suites that wait for the end of it
site_file=/work/site/site.json
site_name=pbx.example # what the server answers to. See calltest/office.py
desks_name=phones.pbx.example # and the front for desk phones. See calltest/fronts.py
phones=phones # which part of tests/Dockerfile
has_server=   # the real one
providers=    # the addresses of all stand-ins for a provider. The tests take a line to no other

case "${1:-}" in
  "" | --selftest) name=calls longest_call=20 ;;
  --server)
    name=server
    sound_ports=10000-10519 # all that there are, for all calls that there can be
    site_file=              # the server brings it
    ;;
  --both) name=both site_file='' has_server=yes ;;
  --disks) name=disks site_file='' has_server=yes ;;
  --hostile) name=hostile ;;
  --faults) name=faults ;;
  --stand-ins) name=stand-ins phones=stand-ins ;;
  --long)
    name=long
    sound_ports=10000-10519
    site_file=
    ;;
  *)
    echo "Unknown option $1. There are --selftest, --server, --both, --disks, --hostile," \
      "--faults, --stand-ins and --long." >&2
    exit 1
    ;;
esac

# A Mac that falls asleep leaves a gap in every call. This ends by itself with the script. -s is for
# a Mac with its screen off, where -i alone does nothing.
if command -v caffeinate >/dev/null; then
  caffeinate -i -s -w $$ >/dev/null 2>&1 &
fi

# shellcheck disable=SC2317,SC2329 # the trap calls it
clean_up() {
  docker rm --force "$run-engine" "$run-server" "$run-front" "$run-guest" "$run-guest-front" \
    "$run-phones-front" "$run-busy-front" "$run-holder" "$run-memory" "$run-crowd-"{1..4} \
    "$run-newcomers-"{1..4} "$run-leavers-"{1..4} "$run-passwords" "$run-phones" \
    >/dev/null 2>&1 || true
  docker volume rm "$run-work" "$run-run" "$run-disk" "$run-data" "$run-kept" "$run-web" \
    "$run-guest-web" "$run-desks" "$run-tls-web" "$run-tls-phones" >/dev/null 2>&1 || true
  docker network rm "$run" "$run-many-"{0,1} >/dev/null 2>&1 || true
  docker image rm "$engine_image" "$server_image" "$web_image" "$desks_image" "$phones_image" \
    >/dev/null 2>&1 || true
  rm -rf "$scratch"
}
scratch=$(mktemp -d)
# What a server finds on its machine: no update is being tried, and the machine has no ID.
mkdir "$scratch/trial" "$scratch/machine" && echo none >"$scratch/machine/machine"
trap clean_up EXIT

# An internal one, so nothing that a test does gets to the internet or to a telephone line. The
# engine finds its address by the way to the internet, which is not there. So it gets a fixed one,
# and Docker allows that only in a range that somebody has chosen. Docker chooses it itself here,
# because it knows which ones this computer uses already. Another run can take it in between.
make_network() {
  local range
  for _ in 1 2 3 4 5; do
    docker network create --internal "$run" >/dev/null || return 1
    range=$(docker network inspect --format '{{(index .IPAM.Config 0).Subnet}}' "$run")
    docker network rm "$run" >/dev/null
    # All others get one of the first 128 addresses, also while the engine is stopped.
    if docker network create --internal --subnet "$range" --ip-range "${range%/*}/25" "$run" \
      >/dev/null 2>&1; then
      engine_address=${range%.*}.200
      return
    fi
  done
  echo "Docker has no range for the network of this run." >&2
  return 1
}

docker build --quiet --tag "$phones_image" --target "$phones" "$root/tests" >/dev/null
make_network

if [ "${1:-}" = --selftest ]; then
  # Docker's own network has a way out. Whoever looks for one before the tests has to see it there.
  if ! docker run --rm --name "$run-phones" --read-only --cap-drop ALL \
    --security-opt no-new-privileges "$phones_image" \
    python3 -c "import sys; from calltest.site import has_a_way_out; sys.exit(not has_a_way_out())"; then
    echo "The tests would not notice that their network has a way out." >&2
    exit 1
  fi
  docker run --rm --name "$run-phones" --init --read-only --cap-drop ALL --network "$run" \
    --security-opt no-new-privileges --tmpfs /work:uid=10001,mode=700,size=128m \
    "$phones_image" python3 -m calltest.selftest
  exit
fi

# One phase of calltest/suite.py. The volume keeps the results from one to the next. The disk of the
# server belongs to the same user as the tests. That of the engine is only there because it is in
# memory, and would be gone when nobody has it.
suite() {
  docker run --rm --interactive --name "$run-phones" --init --read-only --cap-drop ALL \
    --security-opt no-new-privileges --network "$run" --volume "$run-work:/work" \
    --volume "$run-run:/run/engine:ro" \
    ${has_server:+--volume "$run-data:/data" --volume "$run-disk:/disk:ro"} \
    --env RUSTERISK_TEST_RING_SECONDS="$ring_seconds" \
    ${longest_call:+--env RUSTERISK_TEST_MAX_CALL_SECONDS="$longest_call"} \
    --env RUSTERISK_TEST_SOUND_PORTS="$sound_ports" \
    --env RUSTERISK_TEST_ENGINE="${engine_state:-}" \
    --env RUSTERISK_TEST_SERVER_RESTARTS="${server_restarts:-0}" \
    --env RUSTERISK_TEST_FRONT="${front_state:-}" \
    --env RUSTERISK_TEST_PROGRAM="${program:-}" \
    --env RUSTERISK_TEST_PROVIDERS="$providers" \
    --env RUSTERISK_TEST_LONG_MINUTES="${LONG_MINUTES:-}" \
    "$phones_image" python3 -m calltest.suite "$name" "$1"
}

# Like a disk, except that it is small enough to be filled.
make_disk() {
  docker volume create --opt type=tmpfs --opt device=tmpfs \
    --opt "o=size=64m,mode=700,uid=$2,gid=$2" "$run-$1" >/dev/null
}

# Where a server or an engine of this user has its socket for the front.
make_web() {
  docker volume create --opt type=tmpfs --opt device=tmpfs \
    --opt "o=size=64k,mode=755,uid=$2,gid=$2" "$run-$1" >/dev/null
}

# The certificates of both fronts, by an authority that only the tests know.
make_certificates() {
  docker volume create "$run-tls-web" >/dev/null
  docker volume create "$run-tls-phones" >/dev/null
  docker run --rm --user 0:0 --network none --volume "$run-work:/work" \
    --volume "$run-tls-web:/tls/web" --volume "$run-tls-phones:/tls/phones" "$phones_image" \
    python3 -m calltest.certificates "web=$site_name" "phones=$desks_name"
}

# A front as it is to be installed: "web" or "phones", for whoever asks for this name, with the
# volume in which the socket behind it is, and more words for Docker.
start_front() {
  local image=$web_image user=10003
  if [ "$1" = phones ]; then image=$desks_image user=10004; fi
  docker run --detach --name "$run-$2" --network "$run" --network-alias "$2" \
    --read-only --cap-drop ALL --security-opt no-new-privileges --memory 128m --memory-swap 128m \
    --cpus 1 --ulimit core=0 --volume "$run-$3:/run/$1:ro,nocopy" \
    --volume "$run-tls-$1:/tls:ro,nocopy" --tmpfs "/problem:uid=$user,gid=$user,mode=755,size=64k" \
    --env RUSTERISK_NAME="$site_name" --env RUSTERISK_PHONES_NAME="$desks_name" \
    "${@:4}" "$image" >/dev/null
}

# With the settings that come as arguments, such as RUSTERISK_START_EMPTY=yes.
start_server() {
  local settings=() setting
  for setting in "$@"; do settings+=(--env "$setting"); done
  docker run --detach --name "$run-server" --network "$run" \
    --read-only --cap-drop ALL --security-opt no-new-privileges --memory 256m --memory-swap 256m \
    --cpus 1 --pids-limit 64 --ulimit core=0 --restart on-failure \
    --volume "$run-run:/run/engine:ro" --volume "$run-data:/data" \
    --volume "$run-web:/run/web:nocopy" --env RUSTERISK_NAME="$site_name" \
    --volume "$scratch/trial:/trial:ro" --volume "$scratch/machine:/run/rusterisk:ro" \
    ${settings[@]+"${settings[@]}"} "$server_image" >/dev/null
}

build_server() {
  local front=$root/crates/front/Dockerfile
  docker build --quiet --tag "$server_image" --file "$root/server/Dockerfile" "$root" >/dev/null &&
    docker build --quiet --tag "$web_image" --file "$front" --target web "$root" >/dev/null &&
    docker build --quiet --tag "$desks_image" --file "$front" --target phones "$root" >/dev/null
}

if [ -n "$has_server" ]; then
  echo "Building the server and the fronts"
  # Docker Hub sometimes refuses one of GitHub's machines for a moment.
  { build_server || { sleep 30 && build_server; }; } &
  server_build=$!
fi

echo "Building the engine"
dockerfile=$root/crates/engine/Dockerfile
if [ "$name" = faults ]; then
  # What we ship has no switch for this, so that nobody can build it by mistake.
  sed 's/--package engine$/& --features faults/' "$dockerfile" >"$scratch/Dockerfile"
  cp "$dockerfile.dockerignore" "$scratch/Dockerfile.dockerignore"
  dockerfile=$scratch/Dockerfile
fi
docker build --quiet --tag "$engine_image" --file "$dockerfile" "$root" >/dev/null
if [ -n "$has_server" ]; then
  wait "$server_build"
  make_disk disk 10002
  make_disk data 10001
  make_web web 10001
  make_web desks 10002
fi
docker volume create "$run-work" >/dev/null
if [ -n "$has_server" ]; then make_certificates; fi
docker volume create --opt type=tmpfs --opt device=tmpfs \
  --opt o=size=64k,mode=755,uid=10002,gid=10002 "$run-run" >/dev/null
# A stand-in for a provider starts here, at ${engine_address%.*}.201 and on. Then "providers" has all
# these addresses.
suite prepare </dev/null

# As compose.yaml has it, except for what the tests need. That the engine finds its own address is
# shown by crates/engine/tests/container.rs.
docker run --detach --name "$run-engine" --network "$run" --network-alias engine \
  --ip "$engine_address" --env RUSTERISK_ADDRESS="$engine_address" \
  --read-only --cap-drop ALL --security-opt no-new-privileges --memory 512m --memory-swap 512m \
  --pids-limit 64 --ulimit core=0 --restart on-failure \
  --volume "$run-run:/run/engine" \
  ${has_server:+--volume "$run-disk:/var/lib/engine"} \
  --volume "$run-work:/work:ro" ${site_file:+--env RUSTERISK_SITE_FILE="$site_file"} \
  --env RUSTERISK_TEST_RING_SECONDS="$ring_seconds" \
  ${longest_call:+--env RUSTERISK_TEST_MAX_CALL_SECONDS="$longest_call"} \
  --env RUSTERISK_TEST_SOUND_PORTS="$sound_ports" "$engine_image" >/dev/null
is_ready() { grep -q "ready for calls" <<<"$(docker logs "$run-engine" 2>&1)"; }
for _ in $(seq 100); do
  if is_ready; then break; fi
  sleep 0.1
done
if ! is_ready; then
  echo "The engine did not start. It says:" >&2
  docker logs "$run-engine" >&2
  exit 1
fi
# It knows by the sum of its own program which release it is, so it has to be able to read that in this
# image. With a site from a file, it does not look.
if [ -z "$site_file" ] &&
  ! grep -qE "release=[^ ]+ [0-9a-f]{12}$" <<<"$(docker logs "$run-engine" 2>&1)"; then
  echo "The engine does not say which program it is. It says:" >&2
  docker logs "$run-engine" >&2
  exit 1
fi

# How large everything in the image is, when the container started, and when it was ready.
program="$(docker export "$run-engine" | wc -c | tr -d ' ')"
program="$program $(docker inspect --format '{{.State.StartedAt}}' "$run-engine")"
program="$program $(awk '/ready for calls/ { print $1; exit }' \
  <<<"$(docker logs --timestamps "$run-engine" 2>&1)")"

# How often Docker had to start this one again by itself. Docker begins at 0 after each "docker
# start", so whoever starts one or removes it calls "remember" before.
restarts() {
  local now earlier=0
  now=$(docker inspect --format '{{.RestartCount}}' "$run-$1") || return 1
  if [ -f "$scratch/restarts-$1" ]; then earlier=$(<"$scratch/restarts-$1"); fi
  echo $((earlier + now))
}
remember() {
  local all
  all=$(restarts "$1") && echo "$all" >"$scratch/restarts-$1"
}

# What the phones cannot do themselves. They ask for it with a line such as "host: kill server". See
# calltest/host.py.
carry_out() {
  case $1 in
    pause) docker pause "$run-engine" && sleep "$2" && docker unpause "$run-engine" ;;
    freeze) docker pause "$run-$2" ;;
    thaw) docker unpause "$run-$2" ;;
    # It is not always over yet when Docker says that it has killed it.
    kill) docker kill "$run-$2" && docker wait "$run-$2" ;;
    stop) docker stop --timeout 10 "$run-$2" ;;
    start) remember "$2" && docker start "$run-$2" ;;
    state)
      docker inspect "$run-$2" --format \
        '{{with .State}}{{.Running}} {{.ExitCode}} {{$.RestartCount}} {{.OOMKilled}} {{.StartedAt}}{{end}}'
      ;;
    # No desk phone is gone, and yes. There are no accounts here, so any name will do. The server
    # ends for this, sometimes before the command does, and then Docker calls that a failure. So
    # whoever asks for it has to look at what has come of it.
    restored)
      printf 'none\nyes\n' |
        docker exec --interactive "$run-server" rusterisk-server restored nobody ||
        echo "It ended with $?."
      ;;
    # Another container for the server, with other settings.
    server)
      docker logs "$run-server" >>"$scratch/server.log" 2>&1
      remember server && docker rm --force "$run-server" && start_server "${@:2}"
      ;;
    guest) invite "$2" ;;
    disk) change_disk "${@:2}" ;;
    hold) hold "${@:2}" ;;
    # Until it is held, because it has written the file that this was about.
    caught) says holder caught ;;
    release) docker rm --force "$run-holder" ;;
    says) says "${@:2}" ;;
    # As Docker asks them. In the image of the front there is nothing but its program.
    healthcheck)
      case $2 in
        server) docker exec "$run-server" rusterisk-server healthcheck ;;
        front | busy-front) docker exec "$run-$2" /rusterisk-front healthcheck ;;
        *) echo "nobody asks for that" && return 1 ;;
      esac
      ;;
    slow) slow "$2" ;;
    watch) watch ;;
    clients) start_clients "${@:2}" ;;
    many) start_many "${@:2}" ;;
    passwords) check_passwords ;;
    clients-go)
      docker logs "$run-busy-front" >>"$scratch/server.log" 2>&1 || true
      docker rm --force "$run-memory" "$run-crowd-"{1..4} "$run-newcomers-"{1..4} \
        "$run-leavers-"{1..4} "$run-passwords" "$run-busy-front" || true
      ;;
    # Whether Docker asks it how it is. No other word gets from a test to Docker.
    front)
      case "${*:5}" in
        "") start_front "${@:2:3}" ;;
        unasked) start_front "${@:2:3}" --no-healthcheck ;;
        *) echo "nobody knows such a front" && return 1 ;;
      esac
      ;;
    # The last line of a container that has to be running.
    last-word) docker exec "$run-$2" true && docker logs --tail 1 "$run-$2" ;;
    healthy) is_healthy "$2" ;;
    *) echo "nobody knows how to do that" && return 1 ;;
  esac
}

# One more server, which runs as this user. Says the token that lets the tests in.
invite() {
  docker rm --force "$run-guest" "$run-guest-front" >/dev/null 2>&1 || true
  docker volume rm "$run-guest-web" >/dev/null 2>&1 || true
  make_web guest-web "$1" || return 1
  docker run --detach --name "$run-guest" --network "$run" \
    --user "$1:$1" --read-only --cap-drop ALL --security-opt no-new-privileges \
    --volume "$run-run:/run/engine:ro" --tmpfs "/data:uid=$1,mode=700" \
    --volume "$run-guest-web:/run/web:nocopy" --env RUSTERISK_NAME="$site_name" \
    --volume "$scratch/trial:/trial:ro" --volume "$scratch/machine:/run/rusterisk:ro" \
    "$server_image" >/dev/null || return 1
  start_front web guest-front guest-web || return 1
  for _ in $(seq 100); do
    if docker exec "$run-guest" cat /data/admin-token 2>/dev/null; then return; fi
    sleep 0.1
  done
  return 1
}

# What happens to the disk of the engine.
change_disk() {
  local how
  case $1 in
    full) how='! dd if=/dev/zero of=/disk/filler bs=64k 2>/dev/null' ;;
    free) how='rm /disk/filler' ;;
    # It can be read, and takes nothing.
    closed) how='chmod -R u-w /disk && chown 0:0 /disk && chmod 555 /disk' ;;
    open) how='chown 10002:10002 /disk && chmod 700 /disk && chmod -R u+w /disk' ;;
    # An older copy takes its place.
    keep) how='rm -rf /kept/* && cp -a /disk/. /kept/' ;;
    back) how='find /disk -mindepth 1 -delete && cp -a /kept/. /disk/' ;;
    empty) how='find /disk -mindepth 1 -delete' ;;
    # Only looks, at whether the engine was about to use a new site, and at the sites that it has.
    sites)
      how='grep -q "\"trying\":{\"New\":" /disk/starts.json && echo begins; ls /disk/sites/1 2>/dev/null; true'
      ;;
    # Only looks, at how many calls for help are there.
    helps) how='cat /disk/emergency/* 2>/dev/null | wc -l' ;;
    # One byte of each of these files.
    damage)
      how="cd /disk; for f in ${*:2}; do printf '\\1' | dd of=\$f bs=1 seek=40 conv=notrunc; done"
      ;;
    # One of the last entries of the journal.
    damage-entry)
      how="f=\$(ls /disk/journal/* | tail -1); sed -i \$((\$(wc -l <\$f) - 5))s/^./x/ \$f"
      ;;
    *) return 1 ;;
  esac
  docker run --rm --user 0:0 --network none --volume "$run-disk:/disk" --volume "$run-kept:/kept" \
    "$phones_image" sh -c "$how"
}

# Stops one thread of a program until "release", as a disk does that does not answer. See
# calltest/hold.py.
hold() {
  docker rm --force "$run-holder" >/dev/null 2>&1 || true
  docker run --detach --name "$run-holder" --user 0:0 --network none --pid "container:$run-$1" \
    --cap-add SYS_PTRACE ${has_server:+--volume "$run-disk:/var/lib/engine:ro"} \
    "$phones_image" python3 -m calltest.hold "${@:2}" >/dev/null || return 1
  says holder held
}

# Waits until this container has said this word.
says() {
  for _ in $(seq 100); do
    if docker logs "$run-$1" 2>&1 | grep -w "$2"; then return; fi
    sleep 0.1
  done
  docker logs "$run-$1"
  return 1
}

# Waits until Docker thinks so.
is_healthy() {
  local health
  for _ in $(seq 300); do
    health=$(docker inspect --format '{{.State.Health.Status}}' "$run-$1") || return 1
    if [ "$health" = healthy ]; then return; fi
    sleep 0.1
  done
  docker logs "$run-$1"
  return 1
}

# The smallest machine for an office has two processors, and here half of their time goes to somebody
# else. What is left is a quarter of the machine that GitHub gives us, and the front and the server
# share it. On a larger one, each of them has half a processor all the same. Whatever starts anew has
# a whole one again.
slow() {
  local all share
  all=$(docker info --format '{{.NCPU}}') || return 1
  share=$(awk -v all="$all" 'BEGIN { share = all / 8; printf "%.2f", (share < 0.5 ? share : 0.5) }')
  docker update --cpus "$share" "$run-$1" >/dev/null && echo "$share of $all processors"
}

# How much memory the kernel counts against the front and the server. See calltest/memory.py.
watch() {
  local front server
  front=$(docker inspect --format '{{.Id}}' "$run-front") || return 1
  server=$(docker inspect --format '{{.Id}}' "$run-server") || return 1
  docker run --detach --name "$run-memory" --cgroupns host --network none --read-only \
    --cap-drop ALL --security-opt no-new-privileges --volume "$run-work:/work" "$phones_image" \
    python3 -m calltest.memory "front=$front" "server=$server" >/dev/null || return 1
  says memory watches
}

# So many clients of a front, each with an address of its own, and what they are told. See
# calltest/crowd.py, calltest/newcomers.py and calltest/leavers.py.
start_clients() {
  local n
  for n in $(seq "$2"); do
    docker run --detach --name "$run-$1-$n" --network "$run" --read-only --cap-drop ALL \
      --security-opt no-new-privileges --volume "$run-work:/work" "$phones_image" \
      python3 -m "calltest.$1" "${@:3}" "$n" "$2" >/dev/null || return 1
  done
}

# The crowd again, for the front that is named first, and now everybody in it has an address of their
# own. A network for documentation has only 254, so they come from two, and those have no way out
# either. Only a container that ends at once may change a network. It has nothing else of the tests.
start_many() {
  local n first
  local -a ranges=(198.51.100 203.0.113)
  for n in 0 1; do
    docker network create --internal --subnet "${ranges[n]}.0/24" --ip-range "${ranges[n]}.0/28" \
      "$run-many-$n" >/dev/null || return 1
    docker network connect --alias "$1" "$run-many-$n" "$run-$1" || return 1
  done
  for n in {1..4}; do
    first=${ranges[n % 2]}.$((n < 3 ? 64 : 128))
    docker run --detach --name "$run-crowd-$n" --network "$run-many-$((n % 2))" --read-only \
      --cap-drop ALL --security-opt no-new-privileges --volume "$run-work:/work" "$phones_image" \
      python3 -m calltest.crowd "$@" "$first" 64 "$n" 4 >/dev/null || return 1
    docker run --rm --network "container:$run-crowd-$n" --user 0:0 --read-only --cap-drop ALL \
      --cap-add NET_ADMIN --security-opt no-new-privileges "$phones_image" \
      python3 -m calltest.addresses "$first" 64 || return 1
  done
}

# As the user of the front. See calltest/passwords.py.
check_passwords() {
  docker run --detach --name "$run-passwords" --network none --user 10003:10003 --read-only \
    --cap-drop ALL --security-opt no-new-privileges --volume "$run-web:/run/web:ro,nocopy" \
    "$phones_image" python3 -m calltest.passwords >/dev/null || return 1
  says passwords checked
}

# Carries out what they ask for, and answers on channel 3.
obey() {
  local line answer
  local -a order
  while IFS= read -r line; do
    printf '%s\n' "$line"
    [[ $line == "host: "* ]] || continue
    read -r -a order <<<"${line#host: }"
    if answer=$(carry_out "${order[@]}" 2>&1 </dev/null); then answer="done $answer"; fi
    printf '%s\n' "${answer//$'\n'/ }" >&3
  done
}
mkfifo "$scratch/answers"
exec 3<>"$scratch/answers"

if [ -n "$has_server" ]; then
  start_server
  start_front web front web
fi
# If this stops half way, the summary names the tests that did not run, and fails.
suite run <&3 | obey || true

was_running=$(docker inspect --format '{{.State.Running}}' "$run-engine")
started=$SECONDS
docker stop --timeout 10 "$run-engine" >/dev/null
engine_state="$was_running $(docker inspect --format '{{.State.ExitCode}}' "$run-engine")"
engine_state="$engine_state $((SECONDS - started))"
engine_state="$engine_state $(restarts engine)"
if [ -n "$has_server" ]; then
  server_restarts=$(restarts server)
  front_state=$(docker inspect --format '{{.State.Health.Status}}' "$run-front")
  docker stop --timeout 10 "$run-front" >/dev/null
  front_state="$front_state $(docker inspect --format '{{.State.ExitCode}}' "$run-front")"
fi
logs() {
  docker logs "$run-engine"
  if [ -n "$has_server" ]; then
    if [ -f "$scratch/server.log" ]; then cat "$scratch/server.log"; fi
    docker logs "$run-server"
    docker logs "$run-front"
    # Only one test has it.
    if docker container inspect "$run-phones-front" >/dev/null 2>&1; then
      docker logs "$run-phones-front"
    fi
  fi
}
# Tests of the crates that nobody runs yet, so that they are not forgotten.
waiting() {
  find "$root/crates" -name '*.rs' -exec awk '
    /#\[ignore = "waits for/ { split($0, parts, "\""); why = parts[2] }
    why && /fn / { sub(/.*fn /, ""); sub(/\(.*/, ""); print "  " $0 " " why; why = "" }' {} +
}
bad=0
logs 2>&1 | suite summary || bad=1
if [ "$name" = calls ]; then
  echo "Tests in crates/ that wait for something, and do not run:"
  waiting
fi
if [ "$bad" = 0 ]; then exit 0; fi
# Everyone can read this. See masked in calltest/results.py.
end_of_log() {
  echo "The end of the $1's log:"
  # Twice, because two of them can have only one character in between.
  local phone='s/(^|[^0-9a-f])d[0-9a-f]{16}([^0-9a-f]|$)/\1(a phone)\2/g'
  docker logs --tail 40 "$run-$1" 2>&1 | sed -E -e "$phone" -e "$phone"
}
end_of_log engine
if [ -n "$has_server" ]; then
  end_of_log front
  end_of_log server
fi
exit 1
