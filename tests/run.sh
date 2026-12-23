#!/usr/bin/env bash
# Call tests. Needs only Docker.
#
#   tests/run.sh --selftest  prove that the audio check catches bad audio
#
# The tests that place calls start here again as soon as the engine makes calls.
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
export RUSTERISK_TEST_RUN=$$
project="rusterisk-test-$RUSTERISK_TEST_RUN"

# A Mac that falls asleep leaves a gap in every call. This ends by itself with the script. -s is for
# a Mac with its screen off, where -i alone does nothing.
if command -v caffeinate >/dev/null; then
  caffeinate -i -s -w $$ >/dev/null 2>&1 &
fi

if [ "${1:-}" != "--selftest" ]; then
  echo "The engine cannot make calls yet, so there is nothing to test. Only --selftest works." >&2
  exit 1
fi

image="rusterisk-test-calltest:$RUSTERISK_TEST_RUN"
trap 'docker rm -f "$project-selftest" >/dev/null 2>&1 || true
      docker image rm "$image" >/dev/null 2>&1 || true' EXIT
docker build --quiet --tag "$image" "$root/tests" >/dev/null
docker run --rm --name "$project-selftest" --init --read-only --cap-drop ALL \
  --security-opt no-new-privileges --tmpfs /work:uid=10099,mode=700,size=128m \
  "$image" python3 -m calltest.selftest
