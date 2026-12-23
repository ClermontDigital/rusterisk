#!/usr/bin/env bash
# End-to-end call tests. Needs only Docker with Compose 2.24 or later.
#
#   tests/run.sh             build, start a private copy, run every test
#   tests/run.sh --selftest  only prove that the audio check catches bad audio
#
# Each run has its own project name, publishes no ports, and removes only what
# it created. If a test fails, logs and recordings are kept in tests/output/.
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
export RUSTERISK_TEST_RUN=$$
project="rusterisk-test-$RUSTERISK_TEST_RUN"
output="$root/tests/output/$project"

say() { printf '\n== %s (%ss)\n' "$1" "$SECONDS"; }

if [ "${1:-}" = "--selftest" ]; then
  image="rusterisk-test-calltest:$RUSTERISK_TEST_RUN"
  trap 'docker rm -f "$project-selftest" >/dev/null 2>&1 || true
        docker image rm "$image" >/dev/null 2>&1 || true' EXIT
  docker build --quiet --tag "$image" "$root/tests" >/dev/null
  docker run --rm --name "$project-selftest" --init --read-only --cap-drop ALL \
    --security-opt no-new-privileges --tmpfs /work:uid=10099,mode=700,size=128m \
    "$image" python3 -m calltest.selftest
  exit
fi

# A developer's .env and COMPOSE_ settings must not leak into the test setup.
unset COMPOSE_FILE COMPOSE_PROFILES COMPOSE_PROJECT_NAME COMPOSE_ENV_FILES
compose() {
  docker compose --project-name "$project" --project-directory "$root" \
    --env-file /dev/null --file "$root/compose.yaml" \
    --file "$root/tests/compose.test.yaml" "$@"
}
phase() { compose exec -T -e RUSTERISK_TEST_ADDRESSES="$addresses" calltest \
            python3 -m calltest.suite "$1"; }

save_logs() {
  mkdir -p "$output"
  compose logs --no-color --timestamps >"$output/compose.log" 2>&1 || true
  compose ps --all >"$output/containers.txt" 2>&1 || true
  compose exec -T calltest tar -C /work -c --exclude admin-token --exclude state.json . \
    2>/dev/null | tar -x -C "$output" 2>/dev/null || true
  echo "Logs and recordings: tests/output/$project"
}

finish() {
  status=$?
  set +e # clean up whatever else goes wrong
  trap - EXIT INT TERM
  if [ "$status" -ne 0 ]; then
    save_logs
  fi
  say "Removing the test setup"
  compose down --volumes --timeout 3 >/dev/null 2>&1 || true
  for name in server asterisk calltest; do
    docker image rm "rusterisk-test-$name:$RUSTERISK_TEST_RUN" >/dev/null 2>&1 || true
  done
  if [ "$status" -eq 0 ]; then
    echo "PASSED in ${SECONDS}s"
  else
    echo "FAILED in ${SECONDS}s"
  fi
  exit "$status"
}
trap finish EXIT
trap 'exit 130' INT TERM

say "Building images"
# One at a time: compiling the server and Asterisk together needs a lot of memory.
for name in calltest asterisk server; do
  compose build --quiet "$name"
done
compose config --format json |
  docker run --rm --interactive --name "$project-guard" "rusterisk-test-calltest:$RUSTERISK_TEST_RUN" \
    python3 -m calltest.guard "$project"

say "Starting"
compose up --detach --no-build --wait --wait-timeout 90
# Copied out as a tar stream because the server image may have no shell. It goes
# straight to the test container's memory, never to a command line or the host.
compose cp server:/data/admin-token - | tar -xO |
  compose exec -T calltest sh -c 'umask 077; cat >/work/admin-token'
addresses=$(docker inspect --format \
  '{{range .NetworkSettings.Networks}}{{.IPAddress}} {{.GlobalIPv6Address}} {{end}}' \
  "$(compose ps --quiet asterisk)")

say "Server and Asterisk up"
if phase online; then
  say "Server stopped"
  compose stop --timeout 5 server
  phase offline

  say "Asterisk restarted, server still stopped"
  compose restart --no-deps --timeout 5 asterisk
  phase restarted
fi

phase summary
