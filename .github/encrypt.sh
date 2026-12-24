#!/usr/bin/env bash
# Makes found.cms of the folder "found", both in $RUNNER_TEMP. Everyone can read the log of a job and
# download what it keeps, and what is in there can be a hole that is still open. So only the owner of
# the key can read this file, and a job keeps nothing else.
set -euo pipefail

cd "$RUNNER_TEMP"
if tar -cf found.tar found && openssl cms -encrypt -binary -aes256 -outform DER \
  -in found.tar -out locked.cms "$GITHUB_WORKSPACE/.github/fuzz-findings.crt"; then
  mv locked.cms found.cms
else
  echo "::error::It could not be encrypted, so this run keeps nothing of it."
fi
