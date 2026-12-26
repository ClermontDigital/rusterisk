#!/usr/bin/env bash
# Starts Rusterisk with two phones on this computer, to try it by hand. Needs only Docker.
#
#   tests/try.sh                      for softphones on this computer
#   tests/try.sh --network            also for a mobile phone in the same Wi-Fi
#   tests/try.sh --network 10.0.0.5   the same, if the script picks the wrong address
#
# Desk phones need a Linux machine and the network of the host, because Docker on a Mac hides the
# addresses of the phones.
#
# Use --network only in a network that you trust. Others in it may be able to listen to the calls.
#
# It runs until Ctrl+C, and then removes everything that it has started.
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
name="rusterisk-try-$$"

say() { printf '%s\n' "$@"; }
stop() {
  say "" "$@" >&2
  exit 1
}

# The address of this computer in its network.
network_address() {
  local interface
  if command -v ipconfig >/dev/null && command -v route >/dev/null; then # a Mac
    interface=$(route -n get default 2>/dev/null | awk '/interface:/ {print $2}')
    ipconfig getifaddr "${interface:-none}" 2>/dev/null || true
  elif command -v ip >/dev/null; then
    ip -4 route get 192.0.2.1 2>/dev/null | sed -n 's/.* src \([0-9.]*\).*/\1/p'
  fi
}

# Whether it is an address, and one that the internet does not reach.
is_private() {
  local a b c d rest part
  IFS=. read -r a b c d rest <<<"$1"
  [ -z "$rest" ] || return 1
  for part in "$a" "$b" "$c" "$d"; do
    [[ $part =~ ^(0|[1-9][0-9]{0,2})$ ]] && [ "$part" -le 255 ] || return 1
  done
  case "$a.$b" in
    10.* | 192.168) return 0 ;;
    172.*) [ "$b" -ge 16 ] && [ "$b" -le 31 ] ;;
    *) return 1 ;;
  esac
}

address=127.0.0.1
case "${1:-}" in
  "") ;;
  --network)
    address=${2:-$(network_address)}
    [ -n "$address" ] || stop "This computer's address in the network was not found. Name it:" \
      "  tests/try.sh --network 192.168.1.20"
    # Where the internet could reach this computer, it could reach the engine as well.
    is_private "$address" || stop "$address is not an address of a private network. Those begin with" \
      "10., 172.16. to 172.31., or 192.168. This script works only there."
    ;;
  *) stop "Unknown option $1. There is only --network, for phones in the same network." ;;
esac

command -v docker >/dev/null || stop "Docker is missing. Install Docker Desktop from" \
  "https://www.docker.com/products/docker-desktop, start it, and run this again."
docker info >/dev/null 2>&1 || stop "Docker is installed, but it is not running." \
  "Start Docker Desktop, wait until it says that it is running, and run this again."

files=$(mktemp -d)
was_stopped=
# shellcheck disable=SC2317,SC2329 # the trap calls it
clean_up() {
  trap '' INT TERM # a second Ctrl+C would leave something behind
  docker rm --force "$name" >/dev/null 2>&1 || true
  docker image rm "$name" >/dev/null 2>&1 || true
  rm -rf "$files"
  [ -z "$was_stopped" ] || say "" "Stopped. The engine, its settings and both phones are gone."
}
trap clean_up EXIT
trap 'was_stopped=yes; exit 0' INT TERM

say "Building the engine. The first time, this takes several minutes."
docker build --tag "$name" --file "$root/crates/engine/Dockerfile" "$root" ||
  stop "The engine could not be built. The reason is above. Most often this computer has no" \
    "internet, or no space left on its disk."

# Without letters and digits that look alike.
password() {
  head -c 2000 /dev/urandom | LC_ALL=C tr -dc 'a-hjkmnp-z2-9' | cut -c 1-12 |
    sed 's/\(....\)\(....\)\(....\)/\1-\2-\3/'
}
md5_of() {
  if command -v md5sum >/dev/null; then printf %s "$1" | md5sum | cut -d ' ' -f 1
  else printf %s "$1" | md5 -q; fi
}
extension() { # number, user, password
  cat <<END
    { "id": "$(md5_of "$1")", "number": "$1", "name": "Phone $1", "takes_messages": false,
      "shows": null, "minutes_a_day": null, "seconds": 30, "then": null, "away": false,
      "devices": [{
        "id": "$2", "kind": "Desk", "digest": "$(md5_of "$2:rusterisk:$3")",
        "connection_key": null, "can_wake": false, "office": null }] }
END
}

# As short as a username can be to type: a d and 16 digits.
user1=d0000000000000101 user2=d0000000000000102
password1=$(password) password2=$(password)
cat >"$files/site.json" <<END
{
  "format": 1,
  "database": "00000000000000000000000000000001",
  "revision": 1,
  "zone": "Australia/Brisbane",
  "extensions": [
$(extension 101 "$user1" "$password1"),
$(extension 102 "$user2" "$password2")
  ],
  "trunks": [],
  "emergency": [],
  "offices": [{ "id": 1, "name": "Office", "networks": [], "area_code": "07" }],
  "numbers": [], "allowed": [], "groups": [], "schedules": [], "origins": []
}
END
# The engine is another user in there. Here, only its owner can look into the folder, because
# whoever reads this file can sign in as one of the phones.
chmod 0644 "$files/site.json"

say "Starting it."
# Another program can have the usual ports, such as a softphone that is already open. Inside, the
# engine has 5062 to 5081 for phone lines.
started=
for ports in "5060 10000" "5160 11000" "5260 12000" "5360 13000"; do
  read -r port sound <<<"$ports"
  sounds="$sound-$((sound + 39))"
  docker create --name "$name" --memory 512m --pids-limit 64 --cap-drop ALL \
    --log-driver json-file --log-opt max-size=10m --log-opt max-file=2 \
    --security-opt no-new-privileges \
    --publish "$address:$port:$port/udp" --publish "$address:$sounds:$sounds/udp" \
    --env RUSTERISK_SITE_FILE=/site.json --env RUSTERISK_ADDRESS="$address" \
    --env RUSTERISK_LISTEN=0.0.0.0 --env RUSTERISK_TEST_PHONE_PORT="$port" \
    --env RUSTERISK_TEST_SOUND_PORTS="$sounds" "$name" >/dev/null
  # Copied and not mounted, because some Docker programs cannot see every folder of a Mac.
  docker cp "$files/site.json" "$name:/site.json" >/dev/null 2>&1
  if docker start "$name" >/dev/null 2>"$files/error"; then
    started=yes
    break
  fi
  docker rm --force "$name" >/dev/null
  grep -qiE 'address already in use|already allocated|ports are not available' "$files/error" ||
    stop "Docker could not start the engine:" "$(cat "$files/error")"
  if grep -qiE "can.?t assign requested address|cannot assign requested address" "$files/error"; then
    stop "This computer does not have the address $address."
  fi
done
[ -n "$started" ] || stop "Every port that this script tries is taken by another program." \
  "Close other phone programs and other phone systems on this computer, and run this again."

for _ in $(seq 100); do
  docker logs "$name" >"$files/log" 2>&1
  if grep -q "ready for calls" "$files/log"; then break; fi
  if [ "$(docker inspect --format '{{.State.Running}}' "$name")" != true ]; then
    stop "The engine stopped at once. It says:" "$(cat "$files/log")"
  fi
  sleep 0.1
done
grep -q "ready for calls" "$files/log" ||
  stop "The engine is not ready after 10 seconds. It says:" "$(cat "$files/log")"

server=$address
[ "$port" = 5060 ] || server=$address:$port
cat <<END

Rusterisk is running. Set up two phones:

              Phone 101            Phone 102
  Username    $user1    $user2
  Password    $password1       $password2
  Domain      $server
  Transport   UDP, without encryption

In Linphone for the Mac, choose "Third-party SIP account" and type in the four lines of one phone.
Set up the other phone in a second program, such as Telephone from the App Store, because most
programs cannot call themselves. Then dial 102 on the first, or 101 on the second.

000 and all other emergency numbers do NOT work here, because there is no line to the outside.
Do not dial them to see that: a mobile can call them by itself.
END
if [ "$address" = 127.0.0.1 ]; then
  say "Only this computer can reach it. For a mobile phone in the same Wi-Fi: tests/try.sh --network"
else
  say "Everyone in this network can reach it. They need a username and a password to call, but may be" \
    "able to listen to these test calls. Use this only in a network that you trust."
fi
say "" "The passwords are new each time. Press Ctrl+C to stop. What the engine says from now on:" ""

# In the background, because a signal waits for a program that is in front.
docker logs --follow --since "$(date +%s)" "$name" &
wait $! || true
stop "The engine has stopped by itself, with code $(docker inspect --format \
  '{{.State.ExitCode}}' "$name" 2>/dev/null || echo unknown). That should not happen."
