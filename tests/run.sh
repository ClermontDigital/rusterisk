#!/usr/bin/env bash
# Call tests with real softphones. Needs only Docker.
#
#   tests/run.sh             start the engine, place calls, and check what each side hears
#   tests/run.sh --selftest  only prove that the check of the sound catches bad sound
#   tests/run.sh --server    the engine with a server that comes, goes and makes mistakes
#   tests/run.sh --hostile   messages that nobody should send, while two phones talk
#   tests/run.sh --faults    an engine that breaks when someone dials *990 to *993
#   tests/run.sh --stand-ins phones that other people have written
#
# Everything has the number of this run in its name, and nothing is published on this computer. So
# it can run beside a phone system that is in use, and beside other runs.
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
run="rusterisk-test-$$"
engine_image="rusterisk-test-engine:$$"
phones_image="rusterisk-test-calltest:$$"

# Room for 40 legs. The tests place more calls than that, so a leg that is left behind shows.
sound_ports=10000-10079
ring_seconds=5
site_file=/work/site/site.json
phones=phones # which part of tests/Dockerfile

case "${1:-}" in
  "" | --selftest) name=calls ;;
  --server)
    name=server
    sound_ports=10000-10519 # all that there are, for all calls that there can be
    site_file=              # the server brings it
    ;;
  --hostile) name=hostile ;;
  --faults) name=faults ;;
  --stand-ins) name=stand-ins phones=stand-ins ;;
  *)
    echo "Unknown option $1. There are --selftest, --server, --hostile, --faults and" \
      "--stand-ins." >&2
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
  docker rm --force "$run-engine" "$run-phones" >/dev/null 2>&1 || true
  docker volume rm "$run-work" "$run-run" >/dev/null 2>&1 || true
  docker network rm "$run" >/dev/null 2>&1 || true
  docker image rm "$engine_image" "$phones_image" >/dev/null 2>&1 || true
  rm -rf "$scratch"
}
scratch=$(mktemp -d)
trap clean_up EXIT

docker build --quiet --tag "$phones_image" --target "$phones" "$root/tests" >/dev/null

if [ "${1:-}" = --selftest ]; then
  docker run --rm --name "$run-phones" --init --read-only --cap-drop ALL \
    --security-opt no-new-privileges --tmpfs /work:uid=10001,mode=700,size=128m \
    "$phones_image" python3 -m calltest.selftest
  exit
fi

# One phase of calltest/suite.py. The volume keeps the results from one to the next.
suite() {
  docker run --rm --interactive --name "$run-phones" --init --read-only --cap-drop ALL \
    --security-opt no-new-privileges --network "$run" --volume "$run-work:/work" \
    --volume "$run-run:/run/engine:ro" \
    --env RUSTERISK_TEST_RING_SECONDS="$ring_seconds" \
    --env RUSTERISK_TEST_SOUND_PORTS="$sound_ports" \
    --env RUSTERISK_TEST_ENGINE="${engine_state:-}" \
    --env RUSTERISK_TEST_PROGRAM="${program:-}" \
    "$phones_image" python3 -m calltest.suite "$name" "$1"
}

echo "Building the engine"
dockerfile=$root/crates/engine/Dockerfile
if [ "$name" = faults ]; then
  # What we ship has no switch for this, so that nobody can build it by mistake.
  sed 's/--package engine$/& --features faults/' "$dockerfile" >"$scratch/Dockerfile"
  cp "$dockerfile.dockerignore" "$scratch/Dockerfile.dockerignore"
  dockerfile=$scratch/Dockerfile
fi
docker build --quiet --tag "$engine_image" --file "$dockerfile" "$root" >/dev/null
docker network create "$run" >/dev/null
docker volume create "$run-work" >/dev/null
docker volume create --opt type=tmpfs --opt device=tmpfs \
  --opt o=size=64k,mode=755,uid=10002,gid=10002 "$run-run" >/dev/null
suite prepare </dev/null

# As compose.yaml has it, except for what the tests need. The address of the engine is not set, so
# they show that it finds its own.
docker run --detach --name "$run-engine" --network "$run" --network-alias engine \
  --read-only --cap-drop ALL --security-opt no-new-privileges --memory 512m --memory-swap 512m \
  --pids-limit 64 --restart on-failure \
  --volume "$run-run:/run/engine" \
  --volume "$run-work:/work:ro" ${site_file:+--env RUSTERISK_SITE_FILE="$site_file"} \
  --env RUSTERISK_TEST_RING_SECONDS="$ring_seconds" \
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

# How large the program is, when its container started, and when it was ready. It is all that the
# image has in it.
program="$(docker cp "$run-engine:/rusterisk-engine" - | wc -c | tr -d ' ')"
program="$program $(docker inspect --format '{{.State.StartedAt}}' "$run-engine")"
program="$program $(awk '/ready for calls/ { print $1; exit }' \
  <<<"$(docker logs --timestamps "$run-engine" 2>&1)")"

# The phones cannot pause the engine themselves, so they ask for it with "host: pause 8".
obey() {
  while IFS= read -r line; do
    printf '%s\n' "$line"
    if [[ $line =~ ^host:\ pause\ ([0-9]+)$ ]]; then
      docker pause "$run-engine" >/dev/null
      sleep "${BASH_REMATCH[1]}"
      docker unpause "$run-engine" >/dev/null
    fi
  done
}

# If this stops half way, the summary names the tests that did not run, and fails.
suite run </dev/null | obey || true

was_running=$(docker inspect --format '{{.State.Running}}' "$run-engine")
started=$SECONDS
docker stop --timeout 10 "$run-engine" >/dev/null
engine_state="$was_running $(docker inspect --format '{{.State.ExitCode}}' "$run-engine")"
engine_state="$engine_state $((SECONDS - started))"
engine_state="$engine_state $(docker inspect --format '{{.RestartCount}}' "$run-engine")"
if docker logs "$run-engine" 2>&1 | suite summary; then exit 0; fi
echo "The end of the engine's log:"
docker logs --tail 40 "$run-engine"
exit 1
