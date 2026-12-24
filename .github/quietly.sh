#!/usr/bin/env bash
# quietly.sh <minutes> <command>: for tests that can find a hole. Everyone can read the log of a
# job, so when one fails, the log does not say what went wrong. What it has said is in found.cms, for
# the owner of the key. See encrypt.sh. It ends after so many minutes, because GitHub keeps nothing of
# a job that has reached its own limit.
#
# A test in proptest! that hangs does not say what it has tried. With the same seed, which stands in
# the first line of what is kept, it tries the same again.
set -euo pipefail

minutes=$1
shift
mkdir -p "$RUNNER_TEMP/found"
log=$(mktemp "$RUNNER_TEMP/found/XXXXXX")
PROPTEST_RNG_SEED=$(od -An -N8 -tu8 /dev/urandom | tr -d " ")
export PROPTEST_RNG_SEED
if {
  echo "PROPTEST_RNG_SEED=$PROPTEST_RNG_SEED"
  timeout --verbose --kill-after 1m "${minutes}m" "$@"
} >"$log" 2>&1; then
  cat "$log"
  rm "$log"
  exit
fi
echo "::error::It has failed. Do not write about it in public before it is repaired."
"$(dirname "$0")/encrypt.sh"
exit 1
