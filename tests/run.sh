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

# A developer's .env and settings must not leak into the test setup.
unset COMPOSE_FILE COMPOSE_PROFILES COMPOSE_PROJECT_NAME COMPOSE_ENV_FILES \
  RUSTERISK_API_PORT RUSTERISK_WS_URL RUSTERISK_EXTERNAL_ADDRESS \
  RUSTERISK_LOCAL_NETS RUSTERISK_TIMEZONE RUSTERISK_TRUSTED_PROXIES \
  RUSTERISK_START_EMPTY AMI_BIND WS_BIND WS_PERMIT
compose() {
  docker compose --project-name "$project" --project-directory "$root" \
    --env-file /dev/null --file "$root/compose.yaml" \
    --file "$root/tests/compose.test.yaml" "$@"
}
phase() {
  compose exec -T -e RUSTERISK_TEST_ADDRESSES="${addresses:-}" \
    -e RUSTERISK_TEST_ASTERISK_FIRST="${first:-}" -e RUSTERISK_TEST_ASTERISK_NOW="${now:-}" \
    -e RUSTERISK_TEST_SERVER_STATE="${server_state:-}" \
    calltest python3 -m calltest.suite "$1"
}
# Changes whenever the container is started again.
asterisk_start() {
  docker inspect --format '{{.Id}} {{.State.StartedAt}} {{.RestartCount}}' \
    "$(compose ps --quiet asterisk)"
}

save_logs() {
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
  else
    rm -rf "$output"
  fi
  say "Removing the test setup"
  # Not if the guard refused, because the volumes could then be someone else's.
  if [ -n "${guarded:-}" ]; then
    compose down --volumes --timeout 3 >/dev/null 2>&1 || true
  fi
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
mkdir -p "$output"

say "Building images"
# One at a time: compiling the server and Asterisk together needs a lot of memory.
for name in calltest asterisk server; do
  compose build --quiet "$name"
done
awk -v trunk="$root/tests/test-trunk.conf" '
  { print }
  /^; >>> Dial the trunks here/ { marks++; while ((getline line < trunk) > 0) print line }
  END { exit marks != 1 }' "$root/asterisk/config/extensions.conf" >"$output/extensions.conf" ||
  { echo "extensions.conf has no single place marked for trunks" >&2; exit 1; }
chmod 755 "$output" && chmod 644 "$output/extensions.conf"
compose config --format json |
  docker run --rm --interactive --name "$project-guard" "rusterisk-test-calltest:$RUSTERISK_TEST_RUN" \
    python3 -m calltest.guard "$project"
guarded=yes

say "Starting Asterisk, before there is a server"
compose up --detach --no-build asterisk calltest
first=$(asterisk_start)
phase before

say "Starting the server"
compose up --detach --no-build --wait --wait-timeout 90
now=$(asterisk_start)
# Copied out as a tar stream because the server image may have no shell. It goes
# straight to the test container's memory, never to a command line or the host.
compose cp server:/data/admin-token - | tar -xO |
  compose exec -T calltest sh -c 'umask 077; cat >/work/admin-token'
addresses=$(docker inspect --format \
  '{{range .NetworkSettings.Networks}}{{.IPAddress}} {{.GlobalIPv6Address}} {{end}}' \
  "$(compose ps --quiet asterisk)")

say "Server and Asterisk up"
if phase online; then
  say "A phone revoked while the server cannot reach Asterisk"
  server=$(compose ps --quiet server)
  docker network disconnect "${project}_control" "$server"
  phase revoke || true # test 16 reports it

  say "Server stopped"
  compose stop --timeout 5 server
  phase offline

  say "Server started without its database"
  phase losing
  docker run --rm --name "$project-lose" --network none --user 10001:10000 \
    --volume "${project}_server-data:/data" "rusterisk-test-calltest:$RUSTERISK_TEST_RUN" \
    sh -c 'rm /data/rusterisk.db && rm -f /data/rusterisk.db-*'
  docker start "$server" >/dev/null
  for _ in $(seq 50); do
    server_state=$(docker inspect --format '{{.State.Status}} {{.State.ExitCode}}' "$server")
    case "$server_state" in exited*) break ;; esac
    sleep 0.2
  done
  docker logs --since "$(docker inspect --format '{{.State.StartedAt}}' "$server")" "$server" 2>&1 |
    compose exec -T calltest sh -c 'cat >/work/server.log'
  phase lost
  compose stop --timeout 5 server

  say "Asterisk restarted during a call, server still stopped"
  phase restarted &
  phones=$!
  while kill -0 "$phones" 2>/dev/null &&
    ! compose exec -T calltest test -e /work/in-call; do sleep 0.2; done
  asterisk=$(compose ps --quiet asterisk)
  compose stop --timeout 20 asterisk
  code=$(docker inspect --format '{{.State.ExitCode}}' "$asterisk")
  docker start "$asterisk" >/dev/null
  echo "$code" | compose exec -T calltest sh -c 'cat >/work/restarted.new && mv /work/restarted.new /work/restarted'
  wait "$phones"
fi

phase summary
