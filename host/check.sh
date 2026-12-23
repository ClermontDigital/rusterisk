# shellcheck shell=sh disable=SC2154
# "rusterisk check": what is wrong with this machine, and what to do about it. It changes nothing.
# "rusterisk-server check" looks at what can be seen from inside. docs/INSTALL.md has a table
# of what both can say.

problems=0

# problem WHAT ACTION
problem() {
  problems=$((problems + 1))
  printf 'PROBLEM: %s\n  To do: %s\n' "$1" "$2"
}

# Addresses of this machine that the internet can reach.
public_addresses() {
  ip -4 -o address show scope global | awk '{ print $4 }' | grep -Ev \
    '^(10|192\.168|169\.254|172\.(1[6-9]|2[0-9]|3[01])|100\.(6[4-9]|[7-9][0-9]|1[01][0-9]|12[0-7]))\.'
}

# log_of PART: what it has said since it last started.
log_of() {
  id=$(now ps --all --quiet "$1")
  docker logs --since "$(docker inspect --format '{{.State.StartedAt}}' "$id")" "$id" 2>&1
}
errors_of() { log_of "$1" | sed -n 's/^entrypoint: ERROR: //p' | tail -n 3; }

check_parts() {
  for part in proxy relay server asterisk; do
    errors=
    [ "$part" = server ] || errors=$(errors_of "$part")
    [ -z "$errors" ] || problem "The part \"$part\" says: $errors" \
      "Put that right, mostly in $etc/site.env. Then run: rusterisk start"
    [ -n "$errors" ] || [ -n "$(now ps --quiet --status running "$part")" ] ||
      problem "The part \"$part\" does not run." "Run: rusterisk start"
  done
}

# By name, because the proxy refuses everything that does not ask for the name of the site.
check_certificate() {
  name=$(setting RUSTERISK_NAME)
  until=$(timeout 10 openssl s_client -connect 127.0.0.1:443 -servername "$name" 2> /dev/null |
    openssl x509 -noout -enddate 2> /dev/null | sed 's/^notAfter=//')
  # The last word of the proxy about it, if that is a refusal.
  reason=$(log_of proxy |
    grep -E 'certificate issued|while (updating certificate|creating account|processing renewals)' |
    tail -n 1 | sed -n 's/^.*[0-9]#[0-9]*: \(.*\) while .*$/\1/p')
  if [ -z "$until" ]; then
    problem "There is no certificate yet: ${reason:-the proxy has not said why}." \
      "Follow docs/INSTALL.md, step 4. Then run: rusterisk start"
  elif [ -n "$reason" ]; then
    problem "The certificate is not renewed: $reason. The one in use is valid until $until." \
      "Follow docs/INSTALL.md, step 4. Then run: rusterisk start"
  elif ! curl --silent --show-error --insecure --fail --max-time 10 --output /dev/null \
    --resolve "$name:443:127.0.0.1" "https://$name/"; then
    problem "The web pages do not answer." \
      "Look for the reason with: docker logs --tail 20 $project-server-1"
  fi
}

check() {
  say "Checking. Nothing stops. This takes up to a minute."
  docker_fits || problem "Docker is too old." "Install Docker Engine 28 and Compose 2.38, or later."
  [ "$(docker info --format '{{.LiveRestoreEnabled}}')" = true ] ||
    problem "Updates of Docker end all calls." "Set live-restore, as in docs/INSTALL.md, step 3."
  for unit in docker.service rusterisk.service rusterisk-backup.timer; do
    systemctl --quiet is-enabled "$unit" ||
      problem "$unit does not start with this machine." "Run: systemctl enable $unit"
  done
  [ "$(timedatectl show --property NTPSynchronized --value)" = yes ] ||
    problem "The clock does not set itself. When it is wrong, nobody can sign in." \
      "Run: timedatectl set-ntp true. Then wait a few minutes."
  ! grep -qx 1 "$network"/*/route_localnet 2> /dev/null ||
    problem "Docker opens the control port of the phone system to other machines." \
      "Remove \"userland-proxy\": false from /etc/docker/daemon.json, and restart this machine."
  if [ -n "$(public_addresses)" ] && ! ufw status 2> /dev/null | grep -q '^Status: active' &&
    ! firewall-cmd --quiet --state 2> /dev/null; then
    problem "This machine is on the internet without a firewall." "Follow docs/INSTALL.md, step 5."
  fi
  filled_in
  net=$(setting RUSTERISK_BRIDGE)
  net=${net:-172.30.77}.0/28
  ! { ip -4 route show match "$net"; ip -4 route show root "$net"; } |
    grep -Evq '^default| dev br-' ||
    problem "Your network uses the same addresses as the phone system's own ($net)." \
      "Choose another RUSTERISK_BRIDGE in $etc/site.env. Then run: rusterisk start"
  check_parts
  # Without the proxy there is nothing to see, and that has been said.
  [ -z "$(now ps --quiet --status running proxy)" ] || check_certificate
  now exec -T server rusterisk-server check || problems=$((problems + 1))
  if [ ! -s "$etc/backup.pub" ]; then
    problem "There are no backups." "Run: rusterisk backup-key"
  elif [ -z "$(find "$backups" -name 'rusterisk-*.tar.age' -mtime -2)" ]; then
    problem "The last backup is older than two days." "Run: rusterisk backup"
  fi
  [ "$problems" -eq 0 ] || fail "Not everything is right. docs/INSTALL.md says more about each problem."
  say "Everything that this machine can check is right."
}
