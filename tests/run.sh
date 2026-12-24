#!/usr/bin/env bash
# Call tests with real softphones. Needs only Docker.
#
#   tests/run.sh             start the engine, place calls, and check what each side hears
#   tests/run.sh --selftest  only prove that the check of the sound catches bad sound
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

case "${1:-}" in
  "" | --selftest) ;;
  *)
    echo "Unknown option $1. There is only --selftest." >&2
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
  docker volume rm "$run-work" >/dev/null 2>&1 || true
  docker network rm "$run" >/dev/null 2>&1 || true
  docker image rm "$engine_image" "$phones_image" >/dev/null 2>&1 || true
}
trap clean_up EXIT

docker build --quiet --tag "$phones_image" "$root/tests" >/dev/null

if [ "${1:-}" = --selftest ]; then
  docker run --rm --name "$run-phones" --init --read-only --cap-drop ALL \
    --security-opt no-new-privileges --tmpfs /work:uid=10099,mode=700,size=128m \
    "$phones_image" python3 -m calltest.selftest
  exit
fi

# One phase of calltest/suite.py. The volume keeps the results from one to the next.
suite() {
  docker run --rm --interactive --name "$run-phones" --init --read-only --cap-drop ALL \
    --security-opt no-new-privileges --network "$run" --volume "$run-work:/work" \
    --env RUSTERISK_TEST_RING_SECONDS="$ring_seconds" \
    --env RUSTERISK_TEST_SOUND_PORTS="$sound_ports" \
    --env RUSTERISK_TEST_ENGINE="${engine_state:-}" \
    "$phones_image" python3 -m calltest.suite "$1"
}

echo "Building the engine"
docker build --quiet --tag "$engine_image" --file "$root/crates/engine/Dockerfile" "$root" >/dev/null
docker network create "$run" >/dev/null
docker volume create "$run-work" >/dev/null
suite prepare </dev/null

# The address of the engine is not set, so the tests show that it finds its own.
docker run --detach --name "$run-engine" --network "$run" --network-alias engine \
  --read-only --cap-drop ALL --security-opt no-new-privileges --memory 512m --pids-limit 64 \
  --tmpfs /run/engine:uid=10002,mode=755 \
  --volume "$run-work:/work:ro" --env RUSTERISK_SITE_FILE=/work/site/site.json \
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

# If this stops half way, the summary names the tests that did not run, and fails.
suite calls </dev/null || true

was_running=$(docker inspect --format '{{.State.Running}}' "$run-engine")
started=$SECONDS
docker stop --timeout 10 "$run-engine" >/dev/null
engine_state="$was_running $(docker inspect --format '{{.State.ExitCode}}' "$run-engine")"
engine_state="$engine_state $((SECONDS - started))"
if docker logs "$run-engine" 2>&1 | suite summary; then exit 0; fi
echo "The end of the engine's log:"
docker logs --tail 40 "$run-engine"
exit 1
