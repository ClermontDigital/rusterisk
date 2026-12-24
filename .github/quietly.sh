#!/usr/bin/env bash
# quietly.sh <minutes> <command>: for tests that can find a hole. Everyone can read the log of a
# job, so when one fails, the log does not say what went wrong. What it has said is in found.cms, for
# the owner of the key. See encrypt.sh. It ends after so many minutes, because GitHub keeps nothing of
# a job that has reached its own limit.
set -euo pipefail

minutes=$1
shift
mkdir -p "$RUNNER_TEMP/found"
log=$(mktemp "$RUNNER_TEMP/found/XXXXXX")
if timeout --verbose --kill-after 1m "${minutes}m" "$@" >"$log" 2>&1; then
  cat "$log"
  rm "$log"
  exit
fi
echo "::error::It has failed. Do not write about it in public before it is repaired."
"$(dirname "$0")/encrypt.sh"
exit 1
