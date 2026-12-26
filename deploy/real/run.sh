#!/bin/bash
# The three scripts in deploy/, as they are, with the real docker and with stand-in images.
#
#   sudo deploy/real/run.sh update-server|back-server|replace|docker|compose
#
# ONLY on a machine that was made for this run and is thrown away after it, such as a runner that
# GitHub hosts. It writes /etc/rusterisk and /var/lib/rusterisk, takes port 80 for a registry,
# removes containers and restarts Docker. Everywhere else it refuses.
#
# The first four parts run on a compose file of their own, compose.yaml in this folder. The part
# "compose" runs on the compose file of an installation, deploy/compose.yaml, as it is. For
# one look it puts a small network of its own beside the machine, and takes it away again. After
# a run that was killed in the middle of that look, a person takes it away:
#   ip link del rusterisk-out0; ip netns del rusterisk-outside
#
# It says WRONG if a script does not do what it says, or if the way that it names does not lead to
# a good end. A line that begins with "Docker:" says what the real docker did at a place where the
# scripts count on it.
# shellcheck disable=SC2015,SC2046
set -u
trap '' PIPE
export LC_ALL=C BUILDX_NO_DEFAULT_ATTESTATIONS=1
here=$(cd "$(dirname "$0")" && pwd)
from=$(dirname "$here")
part=${1:-}
case $part in
  update-server | back-server | replace | docker | compose) ;;
  *)
    echo 'Which part: update-server, back-server, replace, docker or compose?'
    exit 2
    ;;
esac
# GITHUB_ACTIONS alone is also true on a runner that somebody has set up for themselves.
if [ "${GITHUB_ACTIONS:-}" != true ] || [ "${RUNNER_ENVIRONMENT:-}" != github-hosted ] ||
  [ "$(id -u)" != 0 ] || [ -e /etc/rusterisk ] || [ -e /var/lib/rusterisk ]; then
  echo 'Only as root on a runner that GitHub hosts, where nothing of an installation is.'
  exit 2
fi

# Named by digest, like every other image that the tests use. To update it, change both.
registry=registry:3.1.5@sha256:b16f50434f3fc0f545c4b340b166b0d80f229c027859729bff1407396d006586
top=/var/lib/rusterisk
d=$top/server
c=$top/copies
t=$top/trial/trial
told=/var/lib/rusterisk-told
seen=$told/seen
REAL_DOCKER=$(command -v docker) || exit 1
export REAL_DOCKER
ok=0
bad=0
round=0

want() { # WHAT IS EXPECTED
  if [ "$2" = "$3" ]; then
    ok=$((ok + 1))
    return
  fi
  echo "WRONG  $1: $2, not $3"
  bad=1
  if [ -s "$W/out" ]; then
    echo '       The last script said at its end:'
    tail -n 6 "$W/out" | cut -c1-300 | sed 's/^/       | /'
  fi
}
has() { # WHAT FILE TEXT
  if grep -qF -- "$3" "$2"; then
    ok=$((ok + 1))
  else
    want "$1" "$(tail -n 1 "$2")" "something with: $3"
  fi
}
section() { echo "== $1 (after $SECONDS s)"; }
now() { echo $((${EPOCHREALTIME/./} / 100000)); } # in tenths of a second
tenths() { echo "$(($1 / 10)).$(($1 % 10))"; }
# Docker Hub sometimes refuses one of GitHub's machines for a moment.
twice() {
  "$@" && return
  sleep 60
  "$@"
}

# ---- A registry, the stand-in images, and a machine as the guide describes it ----

registry_ready() {
  for _ in $(seq 150); do
    if curl --silent --fail --output /dev/null http://127.0.0.1/v2/; then return; fi
    sleep 0.2
  done
  echo 'The registry does not answer.'
  exit 1
}
# NAME KIND RELEASE HEALTHY_AFTER ENDS_AFTER [TARGET]: builds it, and prints its name with its
# digest. Then it is only in the registry, so the scripts have to fetch it as on a real machine.
# The scripts take no port in a name, which is why the registry has port 80.
image() {
  local tag=localhost/stand-in-$2:$1 name
  docker build --quiet --target "${6:-checked}" --build-arg "NAME=$1" --build-arg "KIND=$2" \
    --build-arg "RELEASE=$3" --build-arg "HEALTHY_AFTER=$4" --build-arg "ENDS_AFTER=$5" \
    --tag "$tag" "$here" > /dev/null || return 1
  docker push --quiet "$tag" > /dev/null || return 1
  name=$(docker image inspect --format '{{range .RepoDigests}}{{println .}}{{end}}' "$tag" |
    grep -m 1 "^localhost/stand-in-$2@sha256:") || return 1
  docker image rm --force "$tag" > /dev/null
  docker image rm --force "$name" > /dev/null 2>&1
  echo "$name"
}
short() { # the name that the test knows an image by
  case $1 in
    "$O") echo o ;; "$N") echo n ;; "$P") echo p ;; "$L") echo l ;; "$B") echo b ;;
    "$E") echo e ;; "$F") echo f ;; "$G") echo g ;; "$H") echo h ;; "$I") echo i ;;
    "$X") echo x ;; "$Y") echo y ;; "$J") echo j ;; "$S") echo s ;; "$K") echo k ;; "$T") echo t ;; "$M") echo m ;; "$Q") echo q ;; '') echo none ;;
    *) echo another ;;
  esac
}
env_file() {
  printf 'RUSTERISK_NAME=pbx.example\nRUSTERISK_PLACE=office\nSERVER_IMAGE=%s\nENGINE_IMAGE=%s\nPHONES_IMAGE=%s\n' \
    "$O" "$E" "$H"
  # The compose file of an installation has a fourth service, and the same stand-in does for it.
  # Its .env names the one compose file that counts, as example.env does.
  if [ "$part" = compose ]; then printf 'WEB_IMAGE=%s\nCOMPOSE_FILE=compose.yaml\n' "$H"; fi
}

# The same once more, right before the first command that changes the machine: a copy of this
# file without its top stops here as well.
if [ "${GITHUB_ACTIONS:-}" != true ] || [ "${RUNNER_ENVIRONMENT:-}" != github-hosted ] ||
  [ "$(id -u)" != 0 ] || [ -e /etc/rusterisk ] || [ -e /var/lib/rusterisk ]; then
  echo 'Only as root on a runner that GitHub hosts, where nothing of an installation is.'
  exit 2
fi

W=$(mktemp -d) || exit 1
docker version --format 'Docker {{.Server.Version}}'
echo "Compose $(docker compose version --short), bash $BASH_VERSION, $(docker info --format \
  'images in {{.Driver}}')"
twice docker pull --quiet "$registry" > /dev/null || exit 1
docker run --detach --name registry --restart unless-stopped --publish 127.0.0.1:80:5000 \
  "$registry" > /dev/null || exit 1
registry_ready
twice docker build --quiet --target plain "$here" > /dev/null || exit 1
# Servers: the old one, a new one that brings a migration, one that brings none, the one of last
# month, and one that ends after 2 s.
O=$(image o server 1 0 '') && N=$(image n server 2 0 '') && P=$(image p server 1 0 '') &&
  L=$(image l server 1 0 '') && B=$(image b server 2 3 2) &&
  # Engines, which count as healthy once they have run for 3 s: old, new, one that ends after 2 s,
  # and one that ends 9 s after its start.
  E=$(image e engine 1 3 '') && F=$(image f engine 1 3 '') && G=$(image g engine 1 3 2) &&
  M=$(image m engine 1 3 9) &&
  H=$(image h phones 1 0 '') && I=$(image i phones 1 0 '') &&
  # New phones that count as healthy once they have run for 3 s.
  Q=$(image q phones 1 3 '') &&
  # Phones that end after 2 s, and a new server that counts as healthy only after 6 s.
  J=$(image j phones 1 3 2) && S=$(image s server 2 6 '') &&
  # A new server that counts as healthy only after 100 s.
  T=$(image t server 2 100 '') &&
  # Without a health check: one that stays, and one that ends after 2 s.
  X=$(image x plain 1 0 '' plain) && Y=$(image y plain 1 0 2 plain) &&
  # One whose health check never says healthy while the run looks.
  K=$(image k plain 1 100000 '') || {
  echo 'The stand-in images cannot be built.'
  exit 1
}

install -d -m 0700 /etc/rusterisk "$top" "$c"
install -d -m 0755 "$top/trial" "$told" "$told/server" "$told/engine" "$told/phones"
install -d -m 0700 -o 10001 -g 10001 "$d"
install -d -m 0777 "$seen"
install -d -m 0700 -o 10002 -g 10002 "$top/engine"
install -m 0600 -o 10001 -g 10001 /dev/null "$seen/starts"
install -m 0700 "$from/update-server" "$from/back-server" "$from/replace" /etc/rusterisk/
install -m 0600 "$here/compose.yaml" /etc/rusterisk/compose.yaml
if [ "$part" = compose ]; then
  # The compose file of an installation as it is. The other folders that it names and the files of
  # the keys are made as the guide says: by systemd, from the file for tmpfiles. The files of the
  # keys are empty, as on a machine that uses none of them yet.
  install -m 0600 "$from/compose.yaml" /etc/rusterisk/compose.yaml
  tmpfiles_said=$(systemd-tmpfiles --create "$from/machine/rusterisk.conf" 2>&1)
  tmpfiles_end=$?
fi
install -m 0600 /dev/null /etc/rusterisk/.env
cd /etc/rusterisk || exit 1
for s in update-server back-server replace; do
  cmp "$from/$s" "$s" || exit 1
done

# ---- What the test looks at, and what it types ----

containers() {
  docker ps --all --quiet --no-trunc --filter label=com.docker.compose.project=rusterisk \
    --filter "label=com.docker.compose.service=$1" --filter label=com.docker.compose.oneoff=False
}
of() { # SERVICE: whether it runs, and with which image
  local ids
  ids=$(containers "$1")
  case $(grep -c . <<< "$ids") in
    0) echo 'no none' ;;
    1)
      set -- $(docker inspect --format '{{.State.Status}} {{.Config.Image}}' "$ids")
      echo "$([ "$1" = running ] && echo yes || echo no) $(short "$2")"
      ;;
    *) echo several ;;
  esac
}
in_env() { short "$(sed -n "s/^$1_IMAGE=//p" .env)"; }
state() {
  echo "$(of server) $(in_env SERVER) [$(tr '\n' ' ' < "$d/rusterisk.db")] $(test -e "$t" &&
    echo trial)$(test -e "$d/machine" || echo waits)"
}
engine() { echo "$(of engine) $(in_env ENGINE)"; }
phones() { echo "$(of phones) $(in_env PHONES)"; }
pages() { docker compose exec -T server rusterisk-server pages < /dev/null 2> /dev/null || echo none; }
change() { # what a person does on a page
  docker compose exec -T server rusterisk-server change "$1" < /dev/null > /dev/null 2>&1
  echo $?
}
names() { find "$1" -mindepth 1 -maxdepth 1 -printf '%f\n' | sort | tr '\n' ' '; }
lines() { wc -l < "$from/$1"; }
started() { docker inspect --format '{{.Id}} {{.State.StartedAt}} {{.RestartCount}}' $(containers "$1"); }
# Every container of a service: its image, its state and how it ended.
look() {
  local id
  for id in $(containers "$1"); do
    set -- "$1" $(docker inspect --format '{{.Config.Image}} {{.State.Status}} {{.State.ExitCode}}' "$id")
    echo "$(short "$2"):$3:$4"
  done | sort | tr '\n' ' '
}
# Everything that a script could have changed: the containers, and each file with its owner, its
# mode, its place on the disk, its time and what is in it.
all() {
  docker ps --all --no-trunc --format '{{.ID}} {{.State}}' \
    --filter label=com.docker.compose.project=rusterisk | sort
  find /etc/rusterisk "$top" -printf '%p %y %m %U %i %s %T@\n' | sort
  find /etc/rusterisk "$top" -type f -exec sha256sum {} + | sort
}

tell() { echo "$3" > "$told/$1/$2"; } # SERVICE WHAT HOW
calls() {                             # one answer for each time that the server is asked
  round=$((round + 1))
  tell server calls "r$round $*"
}
forget() { rm -f "$told"/server/* "$told"/engine/* "$told"/phones/*; }
start() {
  docker compose up -d --no-deps --wait "$1" > "$W/start" 2>&1 || {
    cat "$W/start"
    echo "The stand-in for $1 does not start."
    exit 1
  }
}
fresh() { # an old server that runs, and what an update of last month left behind
  [ "$PWD" = /etc/rusterisk ] || { echo 'This makes an installation, and only where it stands in /etc/rusterisk.'; exit 2; }
  forget
  env_file > .env
  rm -f .env.new "$W/out"
  if [ -e "$d/rusterisk.db" ] && [ ! -e "$d/machine" ]; then
    install -m 0600 -o 10001 -g 10001 /dev/null "$d/machine"
    echo id > "$d/machine"
  fi
  if [ "$(state 2> /dev/null)" != "$OLD" ]; then
    docker compose rm -sf server > /dev/null 2>&1
    rm -rf "${d:?}"/*
    printf 'migration 1\nold-data\n' > "$d/rusterisk.db"
    : > "$d/rusterisk.db-journal"
    echo id > "$d/machine"
    chown 10001:10001 "$d"/*
    chmod 0600 "$d"/*
    start server
  fi
  if [ "$(of engine)" != 'yes e' ]; then
    docker compose rm -sf engine > /dev/null 2>&1
    start engine
  fi
  if [ "$part" = replace ] && [ "$(of phones)" != 'yes h' ]; then
    docker compose rm -sf phones > /dev/null 2>&1
    start phones
  fi
  rm -rf "${c:?}"/* "${t:?}" "${d:?}"/before.new* "${d:?}/rusterisk.db-wal" "${top:?}/engine/asked" \
    "${seen:?}/asked"
  : > "$seen/starts"
  printf 'migration 1\nlast-month\n' > "$c/before.db"
  echo older > "$c/after.db"
  echo "SERVER_IMAGE=$L" > "$c/image"
  touch "$c/trial"
  chown 10001:10001 "$c/before.db" "$c/after.db"
  chmod 0600 "$c"/*
}
# FOLDER: whether it is a file system of its own and a small one, 1 MiB at most. A step that fills a
# disk asks this first: without its mount, the same folder lies on the disk of the machine.
small() {
  local own above kb
  own=$(stat --format '%d' "$1" 2> /dev/null) && above=$(stat --format '%d' "$1/.." 2> /dev/null) &&
    kb=$(df --output=size -k "$1" 2> /dev/null | tail -n 1 | tr -d ' ') || return 1
  [ -n "$own" ] && [ -n "$above" ] && [ "$own" != "$above" ] && [ "${kb:-0}" -gt 0 ] 2> /dev/null && [ "$kb" -le 1024 ]
}
OLD='yes o o [migration 1 old-data ] '
NEW='yes n n [migration 1 old-data migration 2 ] '
SINCE='yes n n [migration 1 old-data migration 2 since ] '

update() { ./update-server "${1:-$N}" < /dev/null > "$W/out" 2>&1; }
back() { ./back-server "$@" <<< "${SAY:-yes}" > "$W/out" 2>&1; }
# ANSWER ARGUMENTS. The 12 s that replace waits before it looks again are over at once, unless
# SLOWLY is set: see quick/sleep.
swap() {
  local answer=$1 path=$here/quick:$PATH
  shift
  if [ -n "${SLOWLY:-}" ]; then path=$PATH; fi
  PATH=$path ./replace "$@" <<< "$answer" > "$W/out" 2>&1
}
line_of() { grep -n -m 1 -- "$2" "$from/$1" | cut -d : -f 1; } # SCRIPT TEXT: the first line that has it
# SCRIPT LINE ARGUMENTS: the script as it is, ended with KILL once that line is done and before the
# next begins. Docker goes on, and what was written stays, so this is less than a power cut.
kill_after() {
  local script=$1 line=$2
  shift 2
  # The braces keep the note of bash about the kill out of the log.
  {
    PATH=$here/quick:$PATH STOP_AFTER=$line BASH_ENV=$here/stop-after "./$script" "$@" <<< yes \
      > "$W/out" 2>&1
  } 2> /dev/null
}
# WHAT COMMAND: the command with the real docker, but the one docker command that WHAT names fails.
failing() {
  local what=$1
  shift
  FAIL=$what PATH=$here/failing:$PATH "$@"
}
# COMMAND: the command with the real docker, but its first "compose up --wait" does not wait and
# ends with 0 without a word, as Compose can when the time of its wait is over.
silent() {
  : > "$W/silent"
  SILENT=$W/silent PATH=$here/silent:$PATH "$@"
}
by_file() { # what the guide says for a script that has ended without a word
  if [ -e "$t" ]; then back; else docker compose restart --no-deps -t 30 server > /dev/null 2>&1; fi
}
by_word() { # does what the last line says
  case "$(tail -n 1 "$W/out")" in
    *': docker compose restart '*) # as it is printed
      eval "$(tail -n 1 "$W/out" | sed 's/.*: \(docker compose restart.* server\)   .*/\1/')" \
        > /dev/null 2>&1
      ;;
    *'same command again: ./back-server restore'*) back restore ;;
    *'./back-server'*) back ;;
    *'Nothing was changed.'*) ;;
    *) want 'the last line names a way' "$(tail -n 1 "$W/out")" 'a way that the test knows' ;;
  esac
}
# WHAT ARGUMENTS: runs replace, does WHAT while its question waits, and then says yes.
during() {
  local what=$1 pid
  shift
  rm -f "$W/answer"
  mkfifo "$W/answer"
  PATH=$here/quick:$PATH ./replace "$@" < "$W/answer" > "$W/out" 2>&1 &
  pid=$!
  exec 9> "$W/answer"
  for _ in $(seq 600); do # the sentence before the question, and not for ever
    if grep -qE '^(This (ends|closes|touches) |Nothing of |A call to 000 is up\. Nothing of )' "$W/out"; then break; fi
    kill -0 "$pid" 2> /dev/null || break
    sleep 0.1
  done
  eval "$what" > /dev/null 2>&1
  echo yes >&9
  exec 9>&-
  wait "$pid"
}
# WHEN SECOND FIRST...: runs FIRST, and types SECOND in another window once WHEN is so. It leaves
# behind whether WHEN came, how the two ended, and in $W/out2 what the second one said.
beside() {
  local when=$1 then=$2 pid
  shift 2
  "$@" <<< yes > "$W/out" 2>&1 &
  pid=$!
  reached=no
  for _ in $(seq 1200); do
    if eval "$when"; then
      reached=yes
      break
    fi
    kill -0 "$pid" 2> /dev/null || break
    sleep 0.05
  done
  eval "$then" <<< yes > "$W/out2" 2>&1
  second=$?
  wait "$pid"
  first=$?
}
wait_for='Nothing was changed. Another ./update-server, ./back-server or ./replace runs on this machine, or a docker command that one of them has started. Wait for it. If it hangs, stop it in its own window with Ctrl-C and type what it says. If that window is gone, its docker command is over within 3 minutes as a rule: then type this again.'
# SIGNAL WHEN COMMAND...: runs the command in a session of its own, as a terminal gives it, and
# sends the signal to all of it once WHEN is so, as Ctrl-C and a lost connection do. It leaves
# behind whether WHEN came, how the command ended, and after how many tenths of a second.
interrupt() {
  local signal=$1 when=$2 pid began
  shift 2
  setsid env --default-signal=INT "$@" <<< yes > "$W/out" 2>&1 &
  pid=$!
  reached=no
  for _ in $(seq 1200); do
    if eval "$when"; then
      reached=yes
      break
    fi
    kill -0 "$pid" 2> /dev/null || break
    sleep 0.05
  done
  began=$(now)
  kill -s "$signal" -- "-$pid" 2> /dev/null
  { wait "$pid"; } 2> /dev/null
  code=$?
  took=$(($(now) - began))
}
ended() { # waits until the container of a service runs no more
  for _ in $(seq 150); do
    case $(of "$1") in no*) return ;; esac
    sleep 0.2
  done
}
show() { # what a script has said, once, for the reader of the log
  echo "   $1 has said:"
  cut -c1-200 "$W/out" | sed 's/^/   | /'
}
restart_docker() {
  # systemd starts a unit only a few times in a minute, and this run asks for more than that.
  systemctl reset-failed docker.service 2> /dev/null
  systemctl restart docker || {
    echo 'Docker does not start again.'
    exit 1
  }
  for _ in $(seq 150); do
    if docker info > /dev/null 2>&1; then break; fi
    sleep 0.2
  done
  registry_ready
}
# The lines after which a stop has changed nothing at all, as "3 to 20".
unchanged=
same() {
  if [ -z "$unchanged" ]; then unchanged="$1 to $1"; else unchanged="${unchanged% to *} to $1"; fi
}
said_same() {
  if [ -n "$unchanged" ]; then echo "A stop after each of the lines $unchanged: nothing has changed, not a file and not a container."; fi
  unchanged=
}

fresh
other=$(started engine)

# ---- update-server ----

if [ "$part" = update-server ]; then
  # And once more for this part alone, where the run has made an installation of its own.
  if [ "${GITHUB_ACTIONS:-}" != true ] || [ "${RUNNER_ENVIRONMENT:-}" != github-hosted ] || [ "$(id -u)" != 0 ]; then
    echo 'Only as root on a runner that GitHub hosts.'
    exit 2
  fi
  section 'An update, and back'
  fresh
  docker image rm --force "$N" > /dev/null 2>&1
  want 'the new image is not here yet' "$(docker image inspect "$N" > /dev/null 2>&1; echo $?)" 1
  update
  want 'update-server' $? 0
  want 'the new server is on trial' "$(state)" "${NEW}trial"
  want 'its pages are shut' "$(pages)" shut
  has 'it says so' "$W/out" 'ON TRIAL, the pages are shut.'
  want 'nothing else lies beside the database' "$(names "$d")" 'machine rusterisk.db rusterisk.db-journal '
  want 'the copy is the data from before, with the image from before' \
    "$(tr '\n' ' ' < "$c/before.db")$(cat "$c/image")" "migration 1 old-data SERVER_IMAGE=$O"
  want 'nothing else is among the copies' "$(names "$c")" 'before.db image trial '
  want 'trial is one file with two names' "$([ "$t" -ef "$c/trial" ] && stat --format %h "$t")" 2
  want 'the container of the check is gone' \
    "$(docker ps --all --quiet --filter label=com.docker.compose.oneoff=True | wc -l)" 0
  want 'a change is refused meanwhile' "$(change since)" 1
  want 'what the update has written is for root alone' \
    "$(stat --format '%a %U' .env "$c/image" "$c/trial" | tr '\n' ' ')" '600 root 600 root 600 root '
  show update-server
  back
  want 'back-server' $? 0
  show back-server
  want 'it leads back' "$(state)" "$OLD"
  want 'the pages are open' "$(pages)" open
  has 'it says so' "$W/out" 'THE OLD SERVER RUNS, with the data from before the update.'
  want 'and its last line says what the data that is back does not have' "$(tail -n 1 "$W/out")" \
    'Calls to 000 since the update are not in the data that is back now. So no ./replace within an hour from now, whatever it says, unless you know that there was none.'
  want 'the newer database is set aside' "$(tr '\n' ' ' < "$c/after.db")" 'migration 1 old-data migration 2 '
  want 'no server has started with open pages' "$(grep -c open "$seen/starts")" 0

  section 'A good end, and going back after it'
  fresh
  update
  before=$(started server)
  good=$(sed -n 's/^Good: *\(rm .* && sync\)   Then.*/\1/p' "$W/out")
  want 'it names the command for a good end' "$good" "rm $t && sync"
  eval "$good"
  want 'that command opens the pages' "$(pages)" open
  want 'and the server was not started anew for it' "$(started server)" "$before"
  want 'a change is taken now' "$(change since)" 0
  back
  want 'back-server is refused then' $? 1
  has 'and names the way' "$W/out" './back-server restore'
  want 'and changes nothing' "$(state)" "$SINCE"
  SAY=no back restore
  want 'restore without yes is refused' $? 1
  want 'and changes nothing' "$(state)" "$SINCE"
  want 'and does not say that the copy has gone' "$(tail -n 1 "$W/out")" 'Nothing was changed.'
  back restore
  want 'restore with yes' $? 0
  show 'back-server restore'
  want 'the data from before is back, and waits' "$(state) $(pages)" "${OLD}waits waits"
  has 'it says what comes next' "$W/out" 'Type: docker compose exec server rusterisk-server restored ACCOUNT'
  has 'and what that data does not have' "$W/out" 'Calls to 000 since the update are not in the data that is back now.'
  docker compose exec -T server rusterisk-server restored somebody < /dev/null > /dev/null 2>&1
  want 'that command opens the pages' "$(pages)" open
  back restore
  want 'a second restore is refused' $? 1
  want 'and changes nothing' "$(state)" "$OLD"

  section 'An older image'
  older() { ./update-server "$O" < /dev/null > "$W/out" 2>&1; }
  copies() {
    find "$c" -mindepth 1 -printf '%f %m %U %i %s %T@\n' | sort
    sha256sum "$c"/*
  }
  fresh
  update
  rm "${t:?}"
  sync
  before=$(copies)
  older
  want 'an older image that does not know the database is refused' "$? $(state)" \
    '1 no n n [migration 1 old-data migration 2 ] '
  has 'it says which image this is' "$W/out" 'This is the image from before the last update.'
  has 'and it names both ways' "$W/out" 'To go on with the data of today: docker compose restart --no-deps -t 30 server   To go back to the data from before the last update, which sets aside everything since: ./back-server restore'
  want 'the copies are as they were' "$(copies)" "$before"
  want 'and nothing else lies beside the database' "$(names "$d")" 'machine rusterisk.db rusterisk.db-journal '
  SAY=no back restore
  want 'restore without yes is refused' "$? $(state)" '1 no n n [migration 1 old-data migration 2 ] '
  want 'and does not say that the copy has gone' "$(tail -n 1 "$W/out")" 'Nothing was changed.'
  back restore
  want 'restore still works' "$? $(state)" "0 ${OLD}waits"

  fresh
  update "$P"
  rm "${t:?}"
  sync
  want 'a change after a good end' "$(change since)" 0
  older
  want 'an older image that knows the database is an ordinary update' "$? $(state)" \
    '0 yes o o [migration 1 old-data since ] trial'
  has 'it says what comes back' "$W/out" 'come back with it'
  want 'the copy is from just before, with the image that ran until then' \
    "$(tr '\n' ' ' < "$c/before.db")$(cat "$c/image")" "migration 1 old-data since SERVER_IMAGE=$P"
  back
  want 'and back-server leads back from there' "$? $(state)" '0 yes p p [migration 1 old-data since ] '

  section 'What a check and a server can do'
  fresh
  tell server check spoil
  update
  want 'a check that writes into the database itself' "$? $(state)" \
    '0 yes n n [migration 1 old-data spoiled migration 2 ] trial'
  back
  want 'going back brings the data from before it' "$? $(state)" "0 $OLD"
  fresh
  tell server check refuse
  update
  want 'a check that refuses' "$? $(state)" '1 no o o [migration 1 old-data ] '
  want 'leaves no copy of its own' "$(names "$c")$(names "$d")" \
    'after.db before.db image trial machine rusterisk.db rusterisk.db-journal '
  want 'and the copy of last month is there' "$(tr '\n' ' ' < "$c/before.db")" 'migration 1 last-month '
  forget
  by_word
  want 'then what it says' "$(state)" "$OLD"
  fresh
  tell server journal stays
  update
  want 'a journal that is not empty' $? 1
  has 'it says that the server did not end cleanly' "$W/out" \
    'The server did not end cleanly: its database has a journal that is not empty.'
  want 'and its last line names the log, if this comes again' "$(tail -n 1 "$W/out" | grep -c '   Then begin again\.   If this comes again: docker compose logs server$')" 1
  forget
  by_word
  want 'then what it says' "$(state)" "$OLD"
  fresh
  : > "$d/rusterisk.db-wal"
  update
  want 'a journal of the other kind' $? 1
  has 'it says that somebody has to be asked' "$W/out" 'ask before you try again'
  by_word
  want 'then what it says' "$(state)" "$OLD"
  fresh
  calls 9
  update
  want 'a call to 000 does not stop an update of the server' "$? $(state)" "0 ${NEW}trial"
  for x in 1 10 11; do
    fresh
    calls "$x"
    update
    want "calls says $x after the update" "$? $(state)" "1 ${NEW}trial"
    has 'it names the log, and then the way' "$W/out" 'is in its log, which going back throws away: docker compose logs server   Then: ./back-server'
    forget
    by_word
    want 'then what it says' "$(state)" "$OLD"
  done

  section 'What update-server refuses'
  for i in localhost/stand-in-server:n localhost/stand-in-server "$N;x" \
    'localhost/stand-in-server@sha256:12' "${N/localhost/localhost:80}" "$O" ''; do
    fresh
    before=$(all)
    ./update-server "$i" < /dev/null > "$W/out" 2>&1
    want "update to '${i:0:50}'" $? 1
    want 'and nothing has happened' "$(all)" "$before"
    has 'and it says so' "$W/out" 'Nothing was changed.'
  done
  fresh
  before=$(all)
  update "localhost/stand-in-server@sha256:$(printf '%064d' 0)"
  want 'an image that the registry does not have' $? 1
  want 'and nothing has happened' "$(all)" "$before"
  want 'and it says so' "$(tail -n 1 "$W/out")" 'Nothing was changed.'
  fresh
  update
  before=$(all)
  update "$P"
  want 'no second trial' $? 1
  has 'it names both ways' "$W/out" "Nothing was changed. A trial is on, the pages are shut. Good: rm $t && sync   Not good: ./back-server"
  want 'and nothing has happened' "$(all)" "$before"
  docker stop registry > /dev/null
  fresh
  update
  want 'an image that is here needs no registry' "$? $(state)" "0 ${NEW}trial"
  docker start registry > /dev/null
  registry_ready
  fresh
  SERVER_IMAGE=$L update
  want 'a variable of the shell does not count' "$(state)" "${NEW}trial"
  fresh
  mount -t tmpfs tmpfs "$top/trial"
  update
  want 'trial and copies on two file systems' "$? $(state)" '1 no o o [migration 1 old-data ] '
  umount "$top/trial"
  by_word
  want 'then what it says' "$(state)" "$OLD"
  fresh
  sed -i '/^RUSTERISK_PLACE=/d' .env
  before=$(all)
  update
  end=$?
  want 'a line that compose.yaml needs is missing in .env: update-server stops before it stops the server, and nothing has happened' \
    "$([ "$end" != 0 ] && echo stopped) $([ "$(all)" = "$before" ] && echo same)" 'stopped same'
  has 'it says so' "$W/out" 'Nothing was changed. compose.yaml or .env is not right, and the lines above say where.'
  want 'and Docker names the line above that' "$(grep -c RUSTERISK_PLACE "$W/out" | sed 's/^[1-9][0-9]*$/named/')" named

  section 'A full disk'
  fresh
  mount -t tmpfs -o size=64k,mode=0700 tmpfs "$c"
  small "$c" || {
    echo "This step fills a disk, and $c is not a small file system of its own. It is not done."
    exit 1
  }
  printf 'migration 1\nlast-month\n' > "$c/before.db"
  echo older > "$c/after.db"
  echo "SERVER_IMAGE=$L" > "$c/image"
  touch "$c/trial"
  chown 10001:10001 "$c/before.db" "$c/after.db"
  chmod 0600 "$c"/*
  # Never more than that small disk holds, and never without the look at it.
  small "$c" && dd if=/dev/zero of="$c/filler" bs=4k count=16 > /dev/null 2>&1
  update
  want 'no room for the copy' "$? $(state)" '1 no o o [migration 1 old-data ] '
  want 'nothing of the update is left, and the copy of last month is there' \
    "$(names "$d")$(names "$c")$(tr '\n' ' ' < "$c/before.db")" \
    'machine rusterisk.db rusterisk.db-journal after.db before.db filler image trial migration 1 last-month '
  by_word
  want 'then what it says' "$(state)" "$OLD"
  umount "$c"

  section 'A stop after each line of update-server'
  last=$(lines update-server)
  for n in $(seq 3 "$last"); do
    fresh
    before=$(all)
    kill_after update-server "$n" "$N"
    want "update-server is ended after line $n" $? $([ "$n" = "$last" ] && echo 0 || echo 137)
    if [ "$(all)" = "$before" ]; then
      same "$n"
      continue
    fi
    said_same
    by_file
    want "a stop after line $n, then by the guide" "$(state)" "$OLD"
    if [ "$n" = "$(line_of update-server 'check-database before.new')" ]; then
      update
      want 'and then the same update again' "$? $(state)" "0 ${NEW}trial"
    fi
  done
  said_same

  section 'Each docker command of update-server fails'
  for f in pull 'compose stop' check-database 'compose up' 'server calls'; do
    fresh
    docker image rm --force "$N" > /dev/null 2>&1
    failing "$f" update && want "update when '$f' fails" went-on stopped
    by_word
    want "update when '$f' fails, then what it says" "$(state)" "$OLD"
  done

  fresh
  failing 'image inspect' update
  want 'update when nobody can say whether the image is here: it is fetched' "$? $(state)" "0 ${NEW}trial"
  for f in 'compose ps --quiet' 'inspect --format'; do
    fresh
    failing "$f" update && want "update when '$f' fails" went-on stopped
    has 'it says what Docker did not say' "$W/out" 'Docker does not call the server healthy.'
    by_word
    want "update when '$f' fails, then what it says" "$(state)" "$OLD"
  done

  section 'A second script while update-server works'
  fresh
  tell server check slow
  rm -f "$seen/checking"
  beside "test -e $seen/checking" "./update-server $N" ./update-server "$N"
  want 'update-server is typed again while the first one checks the database: the second only says to wait' \
    "$reached $second $(cat "$W/out2")" "yes 1 $wait_for"
  want 'and the first one ends as it does alone, with its copy from before the update' \
    "$first $(state) $(tr '\n' ' ' < "$c/before.db")" "0 ${NEW}trial migration 1 old-data "
  fresh
  tell server check slow
  rm -f "$seen/checking"
  beside "test -e $seen/checking" "PATH=$here/quick:\$PATH ./replace engine $F" ./update-server "$N"
  want 'replace is typed while update-server checks the database: it only says to wait' \
    "$reached $second $(cat "$W/out2")" "yes 1 $wait_for"
  want 'and the update ends as it does alone' "$first $(state)" "0 ${NEW}trial"

  section 'Ctrl-C while update-server waits for Docker'
  fresh
  tell server stop 3
  interrupt INT "test -e $seen/asked" ./update-server "$N"
  want 'Ctrl-C while the old server is being stopped, and it still runs' "$reached $code $(of server)" \
    'yes 1 yes o'
  has 'it says that a person has stopped it' "$W/out" 'STOPPED by hand.'
  ended server
  want 'the old server has ended as it was asked to, and nothing else has changed' \
    "$(look server)$(state)$(names "$c")" 'o:exited:0 no o o [migration 1 old-data ] after.db before.db image trial '
  forget
  by_word
  want 'then what it says' "$(state)" "$OLD"
  fresh
  tell server stop 8
  interrupt INT "test -e $seen/asked" ./update-server "$N"
  want 'the same with a server that takes 8 s to end' "$reached $code $(of server)" 'yes 1 yes o'
  by_word
  want 'then what it says, at once' "$? $(state)" "0 $OLD"
  sleep 9
  want 'and the old server still runs 9 s later' "$(state)" "$OLD"
  fresh
  tell server check slow
  rm -f "$seen/checking"
  interrupt INT "test -e $seen/checking" ./update-server "$N"
  want 'Ctrl-C while the new release checks the copy' "$reached $code" 'yes 1'
  has 'it says that a person has stopped it' "$W/out" 'STOPPED by hand.'
  want 'no copy of the update is left, and the copy of last month is there' \
    "$(names "$d")$(names "$c")$(tr '\n' ' ' < "$c/before.db")" \
    'machine rusterisk.db rusterisk.db-journal after.db before.db image trial migration 1 last-month '
  by_word
  want 'then what it says, at once' "$(state)" "$OLD"
  for _ in $(seq 100); do
    if [ -z "$(docker ps --all --quiet --filter label=com.docker.compose.oneoff=True)" ]; then break; fi
    sleep 0.2
  done
  want 'the container of the check is gone, and has left nothing' \
    "$(docker ps --all --quiet --filter label=com.docker.compose.oneoff=True | wc -l) $(names "$d")" \
    '0 machine rusterisk.db rusterisk.db-journal '
  fresh
  interrupt INT "grep -q '^s ' $seen/starts" ./update-server "$S"
  want 'Ctrl-C while the new server is not healthy yet' "$reached $code $(in_env SERVER) $(test -e "$t" && echo trial)" \
    'yes 1 s trial'
  has 'it names the way' "$W/out" 'Then: ./back-server'
  by_word
  want 'then what it says' "$(state)" "$OLD"
  want 'no server has started with open pages' "$(grep -c open "$seen/starts")" 0

  section 'A new server that ends after 2 s'
  fresh
  began=$SECONDS
  update "$B"
  want 'a new server that ends again and again' "$? $(in_env SERVER) $(test -e "$t" && echo trial)" '1 b trial'
  echo "update-server has waited $((SECONDS - began)) s for it."
  has 'it names the way' "$W/out" 'Then: ./back-server'
  by_word
  want 'then what it says' "$(state)" "$OLD"

  section 'A new server that is healthy only after 100 s'
  fresh
  began=$SECONDS
  update "$T"
  want 'it is taken' "$? $(in_env SERVER) $(test -e "$t" && echo trial)" '0 t trial'
  echo "update-server has waited $((SECONDS - began)) s for it."
  want 'and update-server has waited for it' "$([ $((SECONDS - began)) -ge 100 ] && echo waited)" waited
  back
  want 'and back from there' "$? $(state)" "0 $OLD"

  section 'The wait of compose up ends with 0 for a new server that is not healthy'
  fresh
  silent update "$S"
  want 'update-server stops, and the new server stays on trial' \
    "$? $(in_env SERVER) $(test -e "$t" && echo trial)" '1 s trial'
  has 'it says what Docker says' "$W/out" 'Docker does not call the server healthy.'
  has 'and it names the way' "$W/out" 'Then: ./back-server'
  by_word
  want 'then what it says' "$(state)" "$OLD"
fi

# ---- back-server ----

if [ "$part" = back-server ]; then
  # And once more for this part alone, where the run has made an installation of its own.
  if [ "${GITHUB_ACTIONS:-}" != true ] || [ "${RUNNER_ENVIRONMENT:-}" != github-hosted ] || [ "$(id -u)" != 0 ]; then
    echo 'Only as root on a runner that GitHub hosts.'
    exit 2
  fi
  section 'What back-server refuses'
  fresh
  update
  before=$(all)
  for x in restor -h now; do
    back "$x"
    want "back-server $x" $? 1
    want 'and nothing has happened' "$(all)" "$before"
  done
  fresh
  update
  sed -i '/^RUSTERISK_PLACE=/d' .env
  before=$(all)
  back
  end=$?
  want 'a line that compose.yaml needs is missing in .env while a trial is on: back-server stops before it removes the new server, and nothing has happened' \
    "$([ "$end" != 0 ] && echo stopped) $([ "$(all)" = "$before" ] && echo same)" 'stopped same'
  has 'it says so' "$W/out" 'Nothing was changed. compose.yaml or .env is not right, and the lines above say where.'
  fresh
  before=$(all)
  back
  want 'back without a trial' $? 1
  want 'and nothing has happened' "$(all)" "$before"
  touch "$t"
  back
  want 'back with a trial that a person has made' "$? $(state)" "1 ${OLD}trial"
  has 'it names the way' "$W/out" './back-server restore'
  want 'and the stop names the line that looks for the trial' \
    "$(grep -c "^STOPPED at line $(line_of back-server '^ours || false$')\.\$" "$W/out")" 1
  for x in before.db image; do
    fresh
    update
    rm "${c:?}/${x:?}"
    back
    want "back, and $x has gone" "$? $(state)" "1 ${NEW}trial"
    has 'it names the snapshot' "$W/out" snapshot
    fresh
    update
    rm "${t:?}" "${c:?}/${x:?}"
    back restore
    want "restore, and $x has gone" "$? $(state)" "1 $NEW"
    has 'it names the snapshot' "$W/out" snapshot
  done
  fresh
  update
  back
  back
  want 'a second back is refused' "$? $(state)" "1 $OLD"
  fresh
  update
  back restore
  want 'restore during a trial shuts nothing' "$? $(state) $(pages)" "0 ${OLD} open"
  fresh
  update
  rm "${t:?}"
  SERVER_IMAGE=$L back restore
  want 'a variable of the shell does not count' "$(state)" "${OLD}waits"

  section 'The engine and the server after going back'
  for x in 1 10 11; do
    fresh
    update
    calls "$x"
    back
    want "back, and calls says $x" "$? $(state) $(pages)" "1 ${OLD}trial shut"
    has 'it says why the pages stay shut' "$W/out" 'does not have its site yet'
    has 'and where to look' "$W/out" 'docker compose logs server'
    forget
    by_word
    want 'then what it says' "$(state) $(pages)" "$OLD open"
  done
  fresh
  update
  calls 9
  back
  want 'back during a call to 000' "$? $(state)" "0 $OLD"
  fresh
  update
  tell server journal stays
  back
  want 'back from a new server that leaves a journal behind' "$? $(state)" "0 $OLD"
  want 'that journal has gone with its database' "$(cat "$c/after.db-journal")" 'of migration 2'
  fresh
  update
  tell server leaves 'n late'
  back
  want 'back from a new server that still saves work as it ends' "$? $(state)" "0 $OLD"
  want 'that work is with the database that was set aside' \
    "$(tr '\n' ' ' < "$c/after.db")$(cat "$c/after.db-journal")" 'migration 1 old-data migration 2 late of late'

  fresh
  update
  docker compose stop server > /dev/null 2>&1
  rm "${d:?}/rusterisk.db"
  back
  want 'back from a new server whose database has gone' "$? $(state)" "0 $OLD"

  section 'Ctrl-C while back-server waits for Docker'
  for how in '' restore; do
    fresh
    update
    if [ -n "$how" ]; then rm "${t:?}"; fi
    tell server stop 3
    rm -f "$seen/asked"
    # shellcheck disable=SC2086
    interrupt INT "test -e $seen/asked" ./back-server $how
    want "Ctrl-C while back-server $how has the new server stopped, and it still runs" \
      "$reached $code $(of server)" 'yes 1 yes n'
    has 'it says that a person has stopped it' "$W/out" 'STOPPED by hand.'
    # At once, as a person would, while the server that was asked to stop has not ended yet.
    by_word
    want 'then the same command again, at once' "$? $(state)" "0 $OLD${how:+waits}"
  done

  section 'A second script while back-server works, and while restore waits for its yes'
  fresh
  update
  tell server stop 8
  rm -f "$seen/asked"
  beside "test -e $seen/asked" "./update-server $P" ./back-server
  want 'update-server is typed while back-server stops the new server: it only says to wait' \
    "$reached $second $(cat "$W/out2")" "yes 1 $wait_for"
  want 'and back-server ends as it does alone' "$first $(state)" "0 $OLD"
  for then in ./back-server "./update-server $S"; do
    fresh
    update
    rm "${t:?}"
    sync
    rm -f "$W/answer"
    mkfifo "$W/answer"
    ./back-server restore < "$W/answer" > "$W/out" 2>&1 &
    pid=$!
    exec 9> "$W/answer"
    sleep 3 # by now it waits for its yes
    $then < /dev/null > "$W/out2" 2>&1
    second=$?
    echo yes >&9
    exec 9>&-
    wait "$pid"
    first=$?
    if [ "$then" = ./back-server ]; then
      want 'while restore waits for its yes, back-server is typed in a second window: it gets its own answer' \
        "$second $(grep -c 'This is no trial that update-server made' "$W/out2")" '1 1'
      want 'and restore goes on after the yes' "$first $(state)" "0 ${OLD}waits"
    else
      want 'an update goes on trial while restore waits for its yes: restore puts nothing back' \
        "$first $second $(state)" '1 0 yes s s [migration 1 old-data migration 2 ] trial'
      has 'it says to begin again' "$W/out" \
        'The trial or the copy from before the update is not as it was at the question. Begin again'
    fi
  done

  section 'Restore after an update that has stopped'
  fresh
  tell server check refuse
  update
  forget
  by_word
  want 'a change after it' "$(change since)" 0
  back restore
  want 'restore after an update that stopped at its check is that of the update before' \
    "$? $(state)" '0 yes l l [migration 1 last-month ] waits'
  fresh
  kill_after update-server "$(line_of update-server '^mv .*before.db')" "$N"
  by_file
  back restore
  want 'restore after an update that had put its copy away and never started its server' \
    "$? $(state)" "1 $OLD"
  has 'it says so' "$W/out" 'The update never started its server, so there is nothing to put back'

  section 'A stop after each line of back-server'
  last=$(lines back-server)
  for n in $(seq 3 "$last"); do
    if [ "$(state)" != "${NEW}trial" ] || [ ! "$t" -ef "$c/trial" ] || [ ! -s "$c/before.db" ]; then
      fresh
      update
    fi
    tell server leaves 'n late' # it still saves work as it ends, so the order of the script counts
    before=$(all)
    kill_after back-server "$n"
    want "back-server is ended after line $n" $? $([ "$n" = "$last" ] && echo 0 || echo 137)
    if [ "$(all)" = "$before" ]; then
      same "$n"
      continue
    fi
    said_same
    # Before the guide is followed: after the last lines its restart starts a server whose pages
    # are open by right.
    want "a stop after line $n: no server has started with open pages" "$(grep -c open "$seen/starts")" 0
    by_file
    want "a stop after line $n, then by the guide" "$(state)" "$OLD"
  done
  said_same

  section 'A stop after each line of back-server restore'
  for n in $(seq 3 "$last"); do
    if [ "$(state)" != "$NEW" ] || [ ! -s "$c/before.db" ]; then
      fresh
      update
      rm "${t:?}"
      sync
    fi
    tell server leaves 'n late'
    before=$(all)
    kill_after back-server "$n" restore
    want "back-server restore is ended after line $n" $? $([ "$n" = "$last" ] && echo 0 || echo 137)
    if [ "$(all)" = "$before" ]; then
      same "$n"
      continue
    fi
    said_same
    back restore
    want "a stop after line $n, then the same command again" "$(state)" "${OLD}waits"
  done
  said_same

  section 'Each docker command of back-server fails'
  for how in '' restore; do
    for f in 'compose rm' 'compose up' 'server calls' 'compose ps --quiet' 'inspect --format'; do
      fresh
      update
      if [ -n "$how" ]; then rm "${t:?}"; fi
      # shellcheck disable=SC2086
      failing "$f" back $how && want "back $how when '$f' fails" went-on stopped
      by_word
      want "back $how when '$f' fails, then what it says" "$(state)" "$OLD${how:+waits}"
    done
  done

  section 'The wait of compose up ends with 0 for an old server that is not healthy'
  fresh
  update
  tell server health unwell
  silent back
  want 'back-server stops, and the pages stay shut' "$? $(state) $(pages)" "1 ${OLD}trial shut"
  has 'it says what Docker says' "$W/out" 'Docker does not call the server healthy.'
  has 'and where the reason is' "$W/out" 'The old server did not come up.'
  forget
  by_word
  want 'then what it says' "$(state) $(pages)" "$OLD open"
fi

# ---- replace ----

if [ "$part" = replace ]; then
  # And once more for this part alone, where the run has made an installation of its own.
  if [ "${GITHUB_ACTIONS:-}" != true ] || [ "${RUNNER_ENVIRONMENT:-}" != github-hosted ] || [ "$(id -u)" != 0 ]; then
    echo 'Only as root on a runner that GitHub hosts.'
    exit 2
  fi
  section 'What replace refuses'
  fresh
  before=$(all)
  for s in nobody server Server SERVER '.*' ''; do
    swap yes "$s" "$F"
    want "replace '$s'" $? 1
    has 'it says what there is' "$W/out" ./update-server
  done
  for i in localhost/stand-in-engine:f localhost/stand-in-engine 'localhost/stand-in-engine@sha256:12' ''; do
    swap yes engine "$i"
    want "replace engine '$i'" $? 1
  done
  swap no engine "$F"
  want 'without yes' $? 1
  has 'the way back is named before' "$W/out" "For going back: ./replace engine $E"
  want 'and nothing has happened' "$(all)" "$before"
  sed -i '/^RUSTERISK_PLACE=/d' .env
  before=$(all)
  swap yes engine "$F"
  end=$?
  want 'a line that compose.yaml needs is missing in .env: replace stops before it asks about calls or for a yes, and nothing has happened' \
    "$([ "$end" != 0 ] && echo stopped) $([ "$(all)" = "$before" ] && echo same)" 'stopped same'
  has 'it says so' "$W/out" 'Nothing was changed. compose.yaml or .env is not right, and the lines above say where.'
  want 'Docker names the line above that, and the script says nothing of a way back or of an engine that may be down' \
    "$(grep -c RUSTERISK_PLACE "$W/out" | sed 's/^[1-9][0-9]*$/named/') $(grep -c 'For going back\|may be down\|Nobody knows' "$W/out")" 'named 0'
  fresh

  section 'A new engine, and back'
  swap yes engine "$F"
  want 'with yes' "$? $(engine)" '0 yes f f'
  show replace
  has 'the way back is named after' "$W/out" "Let two phones call each other. If they do not hear each other: ./replace engine $E"
  has 'and what that ends' "$W/out" 'This ends every call that is up.'
  want 'the server was not touched' "$(state)" "$OLD"
  docker stop registry > /dev/null
  swap yes engine "$E"
  want 'going back needs no registry' "$? $(engine)" '0 yes e e'
  docker start registry > /dev/null
  registry_ready
  fresh
  swap yes phones "$I"
  want 'the same for phones' "$? $(phones) $(engine)" '0 yes i i yes e e'
  has 'it says what that closes' "$W/out" 'This closes the connection of every desk phone. They connect again by themselves.'
  has 'and which phones to try' "$W/out" "Let two phones outside the office call each other. If they do not hear each other: ./replace phones $H"
  swap yes phones "$H"
  want 'and back' "$? $(phones)" '0 yes h h'
  fresh
  ENGINE_IMAGE=$L swap yes engine "$F"
  want 'a variable of the shell does not count' "$(engine)" 'yes f f'

  section 'Calls to 000, and an engine that has no site'
  fresh
  before=$(started engine)
  calls 9
  swap yes engine "$F"
  want 'a call to 000 is up' "$? $(started engine)" "1 $before"
  has 'it says so' "$W/out" 'while a call to 000 is up'
  calls 10
  swap yes engine "$F"
  want 'a call to 000 is up, and the engine has another site' "$? $(started engine)" "1 $before"
  has 'it says so' "$W/out" 'while a call to 000 is up'
  for x in 9 10; do
    calls 0 "$x"
    swap yes engine "$F"
    want "calls says $x during the question" "$? $(started engine)" "1 $before"
    has 'it says so' "$W/out" 'while a call to 000 is up'
    calls 1 "$x"
    swap yes engine "$F"
    want "nobody knows, and calls says $x during the question" "$? $(started engine)" "1 $before"
    has 'it says so' "$W/out" 'while a call to 000 is up'
    calls 11 "$x"
    swap yes engine "$F"
    want "calls says 11, and $x during the question" "$? $(started engine)" "1 $before"
    has 'it says so' "$W/out" 'while a call to 000 is up'
  done
  for x in '0 1' '1 0' '0 11' '11 0' '1 11' '11 1'; do
    # shellcheck disable=SC2086
    calls $x
    swap yes engine "$F"
    want "calls says ${x% *}, and ${x#* } during the question" "$? $(started engine)" "1 $before"
    has 'it says so' "$W/out" 'Begin again'
  done
  calls 0 0 9
  swap yes engine "$F"
  want 'a call to 000 comes afterwards' "$? $(engine)" '0 yes f f'
  fresh
  calls 1
  swap yes engine "$F"
  want 'nobody knows' "$? $(engine)" '0 yes f f'
  has 'it says so' "$W/out" 'Nobody knows'
  for x in '137 1' '1 137'; do
    fresh
    # shellcheck disable=SC2086
    calls $x
    swap yes engine "$F"
    want "nobody knows, with another number ($x)" "$? $(engine)" '0 yes f f'
  done
  fresh
  calls 11 11 10
  swap yes engine "$F"
  want 'calls says 11: a person decides, and calls is not asked after the swap' "$? $(engine)" '0 yes f f'
  want 'it says that the engine does not have the site' \
    "$(grep -cx 'The engine does not have the site of this server.' "$W/out")" 1
  want 'and not that nobody knows' "$(grep -c 'Nobody knows' "$W/out")" 0
  fresh
  calls 0 0 11
  swap yes engine "$F"
  want 'the new engine does not get the site: the old one is back' "$? $(engine)" '1 yes e e'
  has 'it says so' "$W/out" 'The old one runs again.'
  fresh
  calls 0 0 1
  swap yes engine "$F"
  want 'nobody can say whether a call to 000 is up on the new engine: it stays, and .env names the old one' \
    "$? $(engine)" '1 yes f e'
  has 'it says what .env names, where to look, how to keep it and how to go back' "$W/out" \
    "Nobody can say whether a call to 000 is up on the new engine, so it stays. .env still names the old one. Look: docker compose exec server rusterisk-server calls   Or ask in the office. To keep the new one, once that ends with 0: ./replace engine $F   It runs already, so that ends no call, whatever its question says. To go back: ./replace engine $E"
  want 'and it does not say that the old one comes back' "$(grep -c 'The old one' "$W/out")" 0
  swap yes engine "$E"
  want 'then the way back that it names' "$? $(engine)" '0 yes e e'
  fresh
  calls 0 0 1
  swap yes engine "$F"
  before=$(started engine)
  calls 0
  swap yes engine "$F"
  want 'or the same command again, once calls says 0: the new one is kept, .env names it, and it was not started again' \
    "$? $(engine) $(started engine)" "0 yes f f $before"
  for x in 1 10 11; do
    fresh
    before=$(started engine)
    calls 0 0 "$x"
    swap yes engine "$E"
    want "the engine that .env names is healthy, and calls says $x: it stops and starts nothing" \
      "$? $(engine) $(started engine)" "1 yes e e $before"
    has 'it says so' "$W/out" \
      'The engine runs, and it is the one that .env names, so there is no other to go back to. It is not started again.'
    want 'and its last line names no way back' "$(tail -n 1 "$W/out" | grep -c './replace')" 0
  done
  for x in 1 10 11; do
    fresh
    calls 0 0 "$x"
    swap yes phones "$I"
    want "new phones that Docker calls healthy are kept, and calls is not asked about them (it would say $x)" \
      "$? $(phones)" '0 yes i i'
  done
  fresh
  calls 0 0 10
  swap yes engine "$F"
  want 'a call to 000 on a new engine without a site is not ended' "$? $(engine)" '1 yes f e'
  has 'it says so, and names the way back' "$W/out" "A call to 000 is up, so engine stays as it is now. When that call is over, type: ./replace engine $E"
  forget
  swap yes engine "$E"
  want 'then what it says' "$? $(engine)" '0 yes e e'

  section 'The server goes away or comes back during the question'
  fresh
  before=$(started engine)
  during 'docker compose stop server' engine "$F"
  want 'the server goes away during the question' "$? $(started engine)" "1 $before"
  has 'it says so' "$W/out" 'Begin again'
  during 'docker compose start server' engine "$F"
  want 'the server comes back during the question' "$? $(started engine)" "1 $before"
  has 'it says that nobody knew' "$W/out" 'Nobody knows'
  has 'and that it has changed' "$W/out" 'Begin again'
  docker compose stop server > /dev/null 2>&1
  calls 9
  during 'docker compose start server' engine "$F"
  want 'it comes back during the question, with a call to 000 up' "$? $(started engine)" "1 $before"
  has 'it says so' "$W/out" 'while a call to 000 is up'
  forget
  docker compose stop server > /dev/null 2>&1
  swap yes engine "$F"
  want 'the server is away: nobody knows, and a person decides' "$? $(engine)" '0 yes f f'
  has 'it says so' "$W/out" 'Nobody knows'

  section 'A service of which nothing runs'
  fresh
  docker compose stop phones > /dev/null 2>&1
  calls 9
  swap yes phones "$I"
  want 'phones that do not run are replaced during a call to 000' "$? $(phones)" '0 yes i i'
  has 'one sentence says why' "$W/out" \
    'A call to 000 is up. Nothing of phones runs, so starting it cuts no call and does not have to wait for that call.'
  want 'and it says nothing about connections that it closes' "$(grep -c 'This closes' "$W/out")" 0
  fresh
  docker compose stop phones > /dev/null 2>&1
  calls 9 0
  swap yes phones "$I"
  want 'the call to 000 is over after the question: the new phones run' "$? $(phones)" '0 yes i i'
  fresh
  docker compose stop phones > /dev/null 2>&1
  calls 0 9
  swap yes phones "$I"
  want 'a call to 000 comes during the question: the new phones run' "$? $(phones)" '0 yes i i'
  has 'one sentence says what that cuts' "$W/out" 'Nothing of phones runs, so starting it cuts no call.'
  for x in '0 1' '1 0' '11 0'; do
    fresh
    docker compose stop phones > /dev/null 2>&1
    # shellcheck disable=SC2086
    calls $x
    swap yes phones "$I"
    want "calls says ${x% *}, and ${x#* } after the question: the new phones run" "$? $(phones)" '0 yes i i'
  done
  fresh
  docker compose stop phones > /dev/null 2>&1
  during 'docker compose start phones' phones "$I"
  want 'the old phones start during the question, which said that nothing runs: nothing is replaced' \
    "$? $(phones)" '1 yes h h'
  has 'it says so' "$W/out" 'Something of phones runs now, and the question said that nothing does. Begin again'
  fresh
  docker compose stop engine > /dev/null 2>&1
  swap yes engine "$F"
  want 'an engine that does not run is replaced' "$? $(engine)" '0 yes f f'
  has 'one sentence says what that cuts' "$W/out" 'Nothing of engine runs, so starting it cuts no call.'
  want 'and not that it ends every call' "$(grep -c 'This ends every call' "$W/out")" 0

  section 'An engine that is started when nothing of the engine runs'
  for x in 0 1 11; do
    fresh
    docker compose stop engine > /dev/null 2>&1
    calls 1 1 "$x"
    swap yes engine "$F"
    end=$?
    if [ "$x" = 0 ]; then
      want 'calls says 0 about the new engine: it is kept, and .env names it' "$end $(engine)" '0 yes f f'
      continue
    fi
    want "calls says $x about the new engine: it stays, and .env names the old one" "$end $(engine)" '1 yes f e'
    has 'it says so, where to look, how to keep it and when to go back' "$W/out" \
      "The new engine runs. Nothing of the engine ran before it, so it stays, and the old one does not come back by itself. .env still names the old one. What calls says stands above. Look again: docker compose exec server rusterisk-server calls   To keep the new one, once that ends with 0: ./replace engine $F   It runs already, so that ends no call, whatever its question says. To go back, only if the old one is not what had failed, and not while a call to 000 is up: ./replace engine $E"
    want 'and it does not say that the old one comes back' "$(grep -c 'The old one' "$W/out")" 0
    before=$(started engine)
    calls 0
    swap yes engine "$F"
    want 'then the command that it names for keeping it, once calls says 0: .env names it, and it was not started again' \
      "$? $(engine) $(started engine)" "0 yes f f $before"
  done
  for x in 0 1; do
    fresh
    docker compose stop engine > /dev/null 2>&1
    calls 1 1 "$x"
    swap yes engine "$E"
    end=$?
    if [ "$x" = 0 ]; then
      want 'the engine that .env names is started, and calls says 0 about it: it ends well' "$end $(engine)" '0 yes e e'
      has 'its last line names the log in place of the same command' "$W/out" \
        'Let two phones call each other. If they do not hear each other: docker compose logs engine'
      continue
    fi
    want "the engine that .env names is started, and calls says $x about it: it runs, and the script ends with 1" \
      "$end $(engine)" '1 yes e e'
    has 'it says so' "$W/out" \
      'The engine runs, and it is the one that .env names, so there is no other to go back to. It is not started again.'
    want 'and its last line names no way back' "$(tail -n 1 "$W/out" | grep -c './replace')" 0
  done
  fresh
  docker compose stop engine > /dev/null 2>&1
  swap yes engine "$G"
  want 'a new engine that ends after 2 s: the old one gets one try, and runs' "$? $(engine)" '1 yes e e'
  want 'and the last line says that nobody has asked about it after that start, and where to look' "$(tail -n 1 "$W/out")" \
    'After this start nobody has asked whether the engine has the site of this server. Look: docker compose exec server rusterisk-server calls'

  section 'A compose file that names an image of its own'
  fresh
  sed -i "s|image: \${ENGINE_IMAGE}|image: $E|" compose.yaml
  swap yes engine "$F"
  want 'replace does not keep the name of an image that Docker has not started' "$? $(engine)" '1 yes e e'
  has 'it says so' "$W/out" 'Docker runs engine with another image. The compose file has to take the image from .env.'
  has 'and that the old one runs' "$W/out" 'The old one runs again.'
  install -m 0600 "$here/compose.yaml" compose.yaml

  section 'A new one that ends after 2 s'
  fresh
  began=$SECONDS
  swap yes engine "$G"
  want 'a new engine that ends after 2 s: the old one is back' "$? $(engine)" '1 yes e e'
  has 'it says so' "$W/out" 'The old one runs again.'
  echo "replace has waited $((SECONDS - began)) s for it, and for the old one."
  docker compose stop server > /dev/null 2>&1
  swap yes engine "$G"
  want 'the same while the server is away' "$? $(engine)" '1 yes e e'
  has 'it says so' "$W/out" 'The old one runs again.'

  fresh
  calls 0 0 9
  swap yes phones "$J"
  want 'new phones that end after 2 s: the old ones are back, and calls is not asked about them' \
    "$? $(phones)" '1 yes h h'
  has 'it says so' "$W/out" 'The old one runs again.'

  section 'A new engine that is healthy after 3 s and ends 9 s after its start'
  fresh
  SLOWLY=1 swap yes engine "$M"
  want 'the old one is back' "$? $(engine)" '1 yes e e'
  has 'it says so' "$W/out" 'The old one runs again.'
  want 'and Docker had called the new one healthy' "$(grep -c 'Docker does not call' "$W/out")" 0

  section 'A second script while replace works, and while it waits for its yes'
  fresh
  tell engine stop 8
  rm -f "$top/engine/asked"
  beside "test -e $top/engine/asked" "PATH=$here/quick:\$PATH ./replace engine $E" \
    env "PATH=$here/quick:$PATH" ./replace engine "$F"
  want 'the way back is typed in a second window while replace stops the old engine: it only says to wait' \
    "$reached $second $(cat "$W/out2")" "yes 1 $wait_for"
  want 'and the first one ends as it does alone' "$first $(engine)" '0 yes f f'
  fresh
  during "sleep 0.5; PATH=$here/quick:\$PATH ./replace phones $I <<< yes > $W/out2 2>&1; echo \$? > $W/second" engine "$F"
  want 'while replace waits for its yes, another replace works in a second window, and the first goes on after the yes' \
    "$? $(cat "$W/second") $(engine) $(phones)" '0 0 yes f f yes i i'
  fresh
  during "sleep 0.5; PATH=$here/quick:\$PATH ./replace engine $F <<< yes > $W/out2 2>&1; echo \$? > $W/second" engine "$F"
  want 'the engine is replaced in a second window while the first replace waits for its yes: the first replaces nothing' \
    "$? $(cat "$W/second") $(engine)" '1 0 yes f f'
  has 'it says to begin again' "$W/out" \
    'Nothing was changed. .env names another image for engine now than at the question. Begin again'
  fresh
  tell engine stop 8
  rm -f "$top/engine/asked"
  PATH=$here/quick:$PATH ./replace engine "$F" <<< yes > "$W/out" 2>&1 &
  pid=$!
  for _ in $(seq 1200); do
    if [ -e "$top/engine/asked" ]; then break; fi
    sleep 0.05
  done
  kill -KILL "$pid"
  { wait "$pid"; } 2> /dev/null
  swap yes engine "$E"
  want 'replace alone is ended with KILL while its docker command goes on: until that is over, the way back only says to wait' \
    "$? $(cat "$W/out")" "1 $wait_for"
  began=$(now)
  flock --timeout 90 /etc/rusterisk true
  free=$?
  echo "The lock was free $(tenths $(($(now) - began))) s later, when that docker command was over."
  forget
  swap yes engine "$E"
  want 'then the lock is free, and the way back runs' "$free $? $(engine)" '0 0 yes e e'

  section 'The printed command, typed at once'
  for who in engine nobody phones; do
    fresh
    service=engine new=$F old=$E mark=$top/engine/asked
    case $who in
      nobody) docker compose stop server > /dev/null 2>&1 ;;
      phones) service=phones new=$I old=$H mark=$seen/asked ;;
    esac
    tell "$service" stop 8
    rm -f "$mark"
    interrupt INT "test -e $mark" ./replace "$service" "$new"
    want "$who: Ctrl-C while Docker stops the old one, which takes 8 s to end" "$reached $code" 'yes 1'
    has "$who: the way back is named" "$W/out" "Type now: ./replace $service $old"
    SLOWLY=1 swap yes "$service" "$old"
    want "$who: then that command, at once: it ends as it does when it is typed late, and the old one runs" \
      "$? $(of "$service") $(in_env "$(echo "$service" | tr '[:lower:]' '[:upper:]')")" \
      "0 yes $(short "$old") $(short "$old")"
    has "$who: and the script says what it did" "$W/out" 'It does not run yet. It is started once more.'
    has "$who: and its last line names the test, and the log in place of the same command" "$W/out" "call each other. If they do not hear each other: docker compose logs $service"
    sleep 9
    want "$who: and it still runs 9 s later" "$(of "$service")" "yes $(short "$old")"
  done

  section 'A stop after each line of replace'
  last=$(lines replace)
  for n in $(seq 3 "$last"); do
    fresh
    before=$(all)
    kill_after replace "$n" engine "$F"
    want "replace is ended after line $n" $? $([ "$n" = "$last" ] && echo 0 || echo 137)
    if [ "$(all)" = "$before" ]; then
      same "$n"
      continue
    fi
    said_same
    if [ "$(engine)" != 'yes f f' ]; then swap yes engine "$F"; fi
    want "a stop after line $n, then the same command again" "$(engine)" 'yes f f'
    swap yes engine "$E"
    want 'and back' "$? $(engine)" '0 yes e e'
  done
  said_same
  # The lines that run only when the new one does not work.
  says=$(line_of replace 'The new one does not work')
  for n in $(seq "$(line_of replace '^else$')" "$(line_of replace '^fi$')"); do
    fresh
    calls 0 0 11
    kill_after replace "$n" engine "$F"
    if [ "$n" -lt "$says" ]; then
      want "the new one has no site, a stop after line $n: it runs, and .env names the old one" \
        "$(engine)" 'yes f e'
    else
      has "the new one has no site, line $n: the script says so" "$W/out" 'The new one does not work.'
      want 'and the old one runs' "$(engine)" 'yes e e'
    fi
    forget
    swap yes engine "$E"
    want "the new one has no site, a stop after line $n, then the command for going back" \
      "$? $(engine)" '0 yes e e'
  done

  section 'Each docker command of replace fails'
  fresh
  docker image rm --force "$F" > /dev/null 2>&1
  before=$(all)
  failing pull swap yes engine "$F"
  want 'replace when pull fails' $? 1
  want 'and nothing has happened' "$(all)" "$before"
  failing 'server calls' swap yes engine "$F"
  want 'replace when calls fails: nobody knows, and a person decides' "$? $(engine)" '0 yes f f'
  has 'it says so' "$W/out" 'Nobody knows'
  fresh
  failing 'image inspect' swap yes engine "$F"
  want 'replace when nobody can say whether the image is here: it is fetched' "$? $(engine)" '0 yes f f'
  fresh
  failing 'compose up' swap yes engine "$F"
  want 'replace when nothing starts' $? 1
  has 'the log is named, and then the way back' "$W/out" \
    "The reason is in the lines above or in: docker compose logs engine   Put it right, then: ./replace engine $E"
  swap yes engine "$E"
  want 'then what it says' "$? $(engine)" '0 yes e e'
  for f in 'compose ps --quiet' 'inspect --format'; do
    fresh
    failing "$f" swap yes engine "$F"
    want "replace when '$f' fails: what Docker does not say does not count as good" "$? $(in_env ENGINE)" '1 e'
    has 'the way back is named' "$W/out" "Put it right, then: ./replace engine $E"
    swap yes engine "$E"
    want 'then what it says' "$? $(engine)" '0 yes e e'
  done

  section 'The wait of compose up ends with 0 for a new one that is not healthy'
  fresh
  silent swap yes engine "$F"
  want 'the old engine is back' "$? $(engine)" '1 yes e e'
  has 'it says what Docker says' "$W/out" 'Docker does not call engine healthy.'
  has 'and that the old one runs' "$W/out" 'The old one runs again.'
  fresh
  calls 1
  silent swap yes engine "$F"
  want 'the same when nobody knows about calls' "$? $(engine)" '1 yes e e'
  has 'it says what Docker says' "$W/out" 'Docker does not call engine healthy.'
  fresh
  silent swap yes phones "$Q"
  want 'the same for phones' "$? $(phones)" '1 yes h h'
  has 'it says what Docker says' "$W/out" 'Docker does not call phones healthy.'
  fresh
  tell engine health unwell
  silent swap yes engine "$F"
  want 'an old engine that is not healthy either: the script does not say that it runs' \
    "$? $(grep -c 'The old one runs again' "$W/out")" '1 0'
  want 'its last line says so, what that means for a call to 000, where the reason is, and then the command' "$(tail -n 1 "$W/out")" \
    "The old one does not work either. While no engine runs, no phone of this system can call 000: use a mobile. The reason is in the lines above or in: docker compose logs engine   Put it right, then: ./replace engine $E"
  want 'and nothing says to type that command now' "$(grep -c 'Type now' "$W/out")" 0
  forget
  swap yes engine "$E"
  want 'then what it says' "$? $(engine)" '0 yes e e'
fi

# ---- What Docker does where the scripts count on it ----

if [ "$part" = docker ]; then
  # And once more for this part alone, where the run has made an installation of its own.
  if [ "${GITHUB_ACTIONS:-}" != true ] || [ "${RUNNER_ENVIRONMENT:-}" != github-hosted ] || [ "$(id -u)" != 0 ]; then
    echo 'Only as root on a runner that GitHub hosts.'
    exit 2
  fi
  section 'An image by its digest'
  docker image rm --force "$F" > /dev/null 2>&1
  a=$(docker image inspect "$F" > /dev/null 2>&1; echo $?)
  docker pull --quiet "$F" > /dev/null
  b=$(docker image inspect "$F" > /dev/null 2>&1; echo $?)
  echo "Docker: \"image inspect NAME@sha256:...\" ends with $a before that image was fetched, and with $b after."
  want 'image inspect finds an image by its digest once it is here' "$a $b" '1 0'

  section 'compose run --rm beside restart: unless-stopped'
  fresh
  docker compose stop server > /dev/null 2>&1
  for how in pass refuse; do
    tell server check "$how"
    cp -a "$d/rusterisk.db" "$d/before.new"
    SERVER_IMAGE=$N docker compose run --rm --no-deps -T server check-database before.new \
      < /dev/null > "$W/out" 2>&1
    eval "$how=$?"
  done
  left=$(docker ps --all --quiet --filter label=com.docker.compose.oneoff=True | wc -l)
  policy=$(docker inspect --format '{{.HostConfig.RestartPolicy.Name}}' $(containers server))
  # shellcheck disable=SC2154
  echo "Docker: \"compose run --rm\" for a service with \"restart: $policy\" ends with $pass when its command passes and with $refuse when it refuses, and leaves $left containers behind."
  # shellcheck disable=SC2154
  want 'compose run --rm works beside that rule' "$policy $pass $refuse $left $(state)" \
    "unless-stopped 0 1 0 no o o [migration 1 old-data ] "

  oneoff() { # the containers that "compose run" has made, each with its state
    local id
    for id in $(docker ps --all --quiet --filter label=com.docker.compose.oneoff=True); do
      docker inspect --format '{{.State.Status}}' "$id"
    done | sort | tr '\n' ' '
  }
  tell server check slow
  cp -a "$d/rusterisk.db" "$d/before.new"
  rm -f "$seen/checking"
  interrupt INT "test -e $seen/checking" env "SERVER_IMAGE=$N" docker compose run --rm --no-deps -T \
    server check-database before.new
  at_once=$(oneoff)
  sleep 8
  echo "Docker: \"compose run --rm\" gets SIGINT while its command runs, which would take 5 s more ($reached). It ends with $code after $(tenths "$took") s. Right after that its containers are: ${at_once:-none}. 8 s later: $(oneoff)$(docker ps --all --quiet --filter label=com.docker.compose.oneoff=True | grep -q . || echo none). The command $(grep -q 'checked by' "$d/before.new" && echo 'went on to its end' || echo 'did not reach its end')."
  docker ps --all --quiet --filter label=com.docker.compose.oneoff=True | xargs -r docker rm --force > /dev/null 2>&1
  rm -f "$d/before.new"
  forget

  section 'What compose up --wait takes as good'
  mkdir "$W/probe"
  cp "$here/probe.yaml" "$W/probe/compose.yaml"
  printf 'PLAIN=%s\nPLAIN_ENDS=%s\nCHECKED=%s\nCHECKED_ENDS=%s\nTURNS=%s\nNEVER=%s\n' "$X" "$Y" "$E" \
    "$G" "$H" "$K" > "$W/probe/.env"
  probe() { (cd "$W/probe" && docker compose "$@"); }
  waited() { # SERVICE [SECONDS]: how "up --wait" ends for it, and after how many tenths of a second
    local began code=0
    began=$(now)
    probe up -d --wait --wait-timeout "${2:-20}" "$1" > "$W/out" 2>&1 || code=$?
    cp "$W/out" "$W/said.$1"
    echo "$code $(($(now) - began))"
  }
  said() { tail -n 1 "$W/said.$1" | cut -c1-200; }
  how() { docker inspect --format "$1" $(probe ps --all --quiet "$2"); }
  health() { # waits until the check of that container says this
    for _ in $(seq 100); do
      if [ "$(how '{{.State.Health.Status}}' turns)" = "$1" ]; then break; fi
      sleep 0.2
    done
  }
  set -- $(waited plain) $(waited plain-ends) $(waited checked) $(waited checked-ends)
  echo "Docker: \"compose up --wait\" for a container without a health check ends with $1 after $(tenths "$2") s, and with $3 after $(tenths "$4") s for one that ends by itself after 2 s."
  echo "Docker: for a container whose health check says healthy after 3 s, it ends with $5 after $(tenths "$6") s. For one that ends by itself after 2 s, before its check is healthy, it ends with $7 after $(tenths "$8") s. It was given 20 s."
  want 'without a health check, a container that runs is good' "$1 $3" '0 0'
  want 'with one, it waits until the check says healthy' "$5 $([ "$6" -ge 30 ] && echo waited)" '0 waited'
  echo "Docker: and Compose says then: $(said checked-ends)"
  want 'and it fails for a container that never gets there' "$7" 1
  asks=$(sed -n "s/^is() { docker inspect --format '\(.*\)' \"\$id\"; }.*/\1/p" "$from/replace")
  set -- $(how "$asks" plain) $(how "$asks" checked)
  echo "Docker: replace asks for '$asks'. Of a container without a health check Docker says: $1 $2, its start, and $([ "$4" = "$X" ] && echo 'the image as .env names it' || echo "the image as $4"). Of one whose check says healthy: $5 $6."
  want 'Docker says none where there is no health check, and names the image as .env does' \
    "$1 $2 $([ "$4" = "$X" ] && echo same) $5 $6 $([ "$8" = "$E" ] && echo same)" \
    'running none same running healthy same'
  tell phones health unwell
  set -- $(waited turns)
  echo "Docker: for a container whose health check says unhealthy, it ends with $1 after $(tenths "$2") s. Compose says then: $(said turns)"
  want 'and it fails for a check that says unhealthy' "$1 $([ "$2" -lt 150 ] && echo early)" '1 early'

  # Six times, because Compose does not end with the same number each time.
  ends='' in_time=0 states='' with_0='' with_1=''
  for given in 2 5 2 5 2 5; do
    set -- $(waited never "$given")
    ends="$ends$1 "
    states="$states$(how '{{.State.Health.Status}}' never) "
    case $1 in
      0) with_0=$(said never) ;;
      1) with_1=$(said never) ;;
    esac
    if [ "$1" -le 1 ] && [ "$2" -ge $((given * 10)) ] && [ "$2" -lt $((given * 10 + 100)) ]; then in_time=$((in_time + 1)); fi
    probe rm -sf never > /dev/null 2>&1
  done
  echo "Docker: for a container whose health check says neither healthy nor unhealthy, and that is given 2 s and 5 s in turn, six times, it ends with: ${ends% }. Docker itself says of that container then: $(echo "$states" | tr ' ' '\n' | sort -u | xargs)"
  echo "Docker: when it ends with 0, Compose says: ${with_0:-(not seen in this run)}"
  echo "Docker: when it ends with 1, Compose says: ${with_1:-(not seen in this run)}"
  want 'and it gives up each time when its time is over, with 0 or with 1' "$in_time" 6
  want 'and Docker does not call that container healthy then' "$states" \
    'starting starting starting starting starting starting '

  section 'A health check that turns to unhealthy'
  tell phones health well
  health healthy
  before=$(how '{{.Id}} {{.State.Status}} {{.State.StartedAt}} {{.RestartCount}}' turns)
  tell phones health unwell
  health unhealthy
  sleep 8
  echo "Docker: a container whose health check has turned from healthy to $(how '{{.State.Health.Status}}' turns) is $(how '{{.State.Status}}' turns) 8 s later, and was started anew $(how '{{.RestartCount}}' turns) times."
  want 'unhealthy restarts nothing' "$(how '{{.State.Health.Status}}' turns) $(how '{{.Id}} {{.State.Status}} {{.State.StartedAt}} {{.RestartCount}}' turns)" "unhealthy $before"

  section 'A container that is still being stopped'
  made() { # every container of a service of the probe: its image and its state
    local id
    for id in $(probe ps --all --quiet "$1"); do
      set -- "$1" $(docker inspect --format '{{.Config.Image}} {{.State.Status}}' "$id")
      echo "$(short "$2"):$3"
    done | sort | tr '\n' ' '
  }
  asked() { # waits until the container says that it was asked to stop
    for _ in $(seq 200); do
      if [ -e "$seen/asked" ]; then return; fi
      sleep 0.05
    done
  }
  tell phones health well
  tell phones stop 8
  health healthy
  rm -f "$seen/asked"
  probe stop turns > /dev/null 2>&1 &
  stopping=$!
  asked
  is=$(how '{{.State.Status}}' turns)
  probe start turns > /dev/null 2>&1
  start=$?
  set -- $(waited turns)
  wait "$stopping"
  sleep 2
  echo "Docker: a container that was asked to stop, and takes 8 s to end, is $is meanwhile. \"compose start\" ends with $start then, and \"compose up --wait\" with $1. Once the container has ended, it is $(how '{{.State.Status}}' turns)."
  want 'a command that comes while a container is being stopped does not start it' \
    "$is $start $1 $(how '{{.State.Status}}' turns)" 'running 0 0 exited'
  forget

  section 'A container that does not end when it is asked'
  tell phones health well
  tell phones stop 100
  waited turns > /dev/null
  health healthy
  rm -f "$seen/asked"
  began=$(now)
  probe stop turns > /dev/null 2>&1 &
  stopping=$!
  asked
  for _ in $(seq 300); do
    if [ "$(how '{{.State.Status}}' turns)" != running ]; then break; fi
    sleep 0.1
  done
  took=$(($(now) - began))
  wait "$stopping"
  echo "Docker: a container that does not end when it is asked to is $(how '{{.State.Status}}' turns) $(tenths "$took") s after \"compose stop\" began, with the code $(how '{{.State.ExitCode}}' turns)."
  want 'Docker ends it by force after 10 s' \
    "$(how '{{.State.Status}} {{.State.ExitCode}}' turns) $([ "$took" -ge 100 ] && [ "$took" -lt 120 ] && echo 'in time')" \
    'exited 137 in time'
  forget

  section 'compose restart for a container that is still being stopped'
  tell phones health well
  tell phones stop 8
  probe up -d --wait turns > /dev/null 2>&1
  health healthy
  before=$(how '{{.State.StartedAt}}' turns)
  rm -f "$seen/asked"
  probe stop turns > /dev/null 2>&1 &
  stopping=$!
  asked
  is=$(how '{{.State.Status}}' turns)
  began=$(now)
  probe restart --no-deps -t 30 turns > "$W/out" 2>&1
  code=$?
  took=$(($(now) - began))
  wait "$stopping"
  set -- "$(made turns)" "$([ "$(how '{{.State.StartedAt}}' turns)" != "$before" ] && echo 'started anew' || echo 'not started anew')"
  sleep 4
  echo "Docker: \"compose restart\" comes while a container is being stopped ($is), which takes 8 s to end. It ends with $code after $(tenths "$took") s. Then there is, as image:state: $1, $2. 4 s later: $(made turns)"
  want 'compose restart waits until the container has ended, and then starts it' \
    "$is $code $1$2 $(made turns)$([ "$took" -ge 50 ] && echo waited)" \
    'running 0 h:running started anew h:running waited'
  show 'compose restart'

  section 'compose up while the old container of a service is still being stopped'
  tell phones stop 8
  health healthy
  rm -f "$seen/asked"
  interrupt INT "test -e $seen/asked" env --chdir="$W/probe" "TURNS=$I" docker compose up -d --no-deps \
    --wait --wait-timeout 60 turns
  set -- "$reached" "$code" "$(made turns)"
  began=$(now)
  probe up -d --no-deps --wait --wait-timeout 60 turns > "$W/out" 2>&1
  code=$?
  took=$(($(now) - began))
  at_once=$(made turns)
  sleep 11
  echo "Docker: \"compose up\" with a new image gets SIGINT while it stops the old container, which takes 8 s to end ($1, it ends with $2). Then there is: $3. \"compose up --wait\" with the old image comes at once: it ends with $code after $(tenths "$took") s, and there is: $at_once. Once nothing is being stopped any more: $(made turns)"
  want 'compose up for the old image takes a container that is being stopped as one that runs' \
    "$1 $2 $3$code $at_once$(made turns)" 'yes 130 h:running i:created 0 h:running h:exited '
  show 'compose up'
  probe rm -sf turns > /dev/null 2>&1
  probe up -d --wait turns > /dev/null 2>&1
  health healthy
  rm -f "$seen/asked"
  interrupt INT "test -e $seen/asked" env --chdir="$W/probe" "TURNS=$I" docker compose up -d --no-deps \
    --wait --wait-timeout 60 turns
  set -- "$reached" "$code" "$(made turns)"
  began=$(now)
  TURNS=$I probe up -d --no-deps --wait --wait-timeout 60 turns > "$W/out" 2>&1
  code=$?
  took=$(($(now) - began))
  at_once=$(made turns)
  both=$(probe ps --quiet turns | grep -c .)
  sleep 11
  echo "Docker: the same \"compose up --wait\" with the new image comes again at once after such a SIGINT ($1, the first one ended with $2, and there was: $3). It ends with $code after $(tenths "$took") s. Then there is: ${at_once}and \"compose ps --quiet\" names $both. 11 s later: $(made turns)"
  show 'compose up'
  forget

  section 'A service that has no container'
  probe rm -sf turns > /dev/null 2>&1
  probe start turns > "$W/out" 2>&1
  start=$?
  probe restart --no-deps -t 30 turns > "$W/out" 2>&1
  code=$?
  echo "Docker: for a service that has no container, \"compose start\" ends with $start and \"compose restart\" with $code, and says: $(tail -n 1 "$W/out" | cut -c1-120). Then there is: $(made turns)$(made turns | grep -q . || echo none)"
  want 'start and restart do nothing for a service without a container, and say nothing' \
    "$start $code [$(made turns)]" '0 0 []'

  section 'A restart and the services that need the one that is restarted'
  anew() { # SERVICE WHEN: whether it has started since
    [ "$(how '{{.State.StartedAt}}' "$1")" != "$2" ] && echo 'started anew' || echo 'not touched'
  }
  probe up -d second > /dev/null 2>&1
  before=$(how '{{.State.StartedAt}}' second)
  probe restart --no-deps -t 30 first > /dev/null 2>&1
  set -- "$(anew second "$before")"
  probe restart -t 30 first > /dev/null 2>&1
  echo "Docker: \"compose restart --no-deps\" for a service that another one needs: the other one is $1. Without --no-deps: $(anew second "$before")."
  want 'a restart leaves alone the services that need the one that is restarted' \
    "$1, $(anew second "$before")" 'not touched, not touched'
  probe rm -sf first second > /dev/null 2>&1

  section 'After compose stop, and after a restart of the daemon'
  probe stop checked > /dev/null 2>&1
  named() { # SERVICE: how many containers "compose ps --status running" names for it, and how it ends
    local ids code=0
    ids=$(probe ps --status running --quiet "$1" 2> /dev/null) || code=$?
    echo "$(grep -c . <<< "$ids") $code"
  }
  set -- "$(named checked)" "$(named turns)" "$(named plain)"
  echo "Docker: \"compose ps --status running --quiet\" names ${3% *} for a service that runs. For one that \"compose stop\" has stopped it names ${1% *} and ends with ${1#* }, and for one that has no container ${2% *} and ${2#* }."
  want 'compose ps --status running names what runs, nothing that was stopped, and nothing for a service that has no container' \
    "$1, $2, $3" '0 0, 0 0, 1 0'
  before=$(how '{{.State.StartedAt}}' plain)
  restart_docker
  sleep 3
  set -- "$(how '{{.State.Status}}' plain)" "$(how '{{.State.Status}}' checked)" \
    "$([ "$(how '{{.State.StartedAt}}' plain)" != "$before" ] && echo anew)"
  echo "Docker: after a restart of the daemon, a container with \"restart: unless-stopped\" is $1, and one that \"compose stop\" had stopped before is $2."
  want 'what was stopped by hand stays stopped, and the rest comes back' "$*" 'running exited anew'
  probe down > /dev/null 2>&1

  fresh
  kill_after update-server "$(line_of update-server '^docker compose stop')" "$N"
  restart_docker
  sleep 3
  want 'update-server is ended after it has stopped the server, then Docker starts anew: the server stays stopped' \
    "$(state)" 'no o o [migration 1 old-data ] '
  by_file
  want 'then by the guide' "$(state)" "$OLD"
  fresh
  kill_after update-server "$(line_of update-server '^docker compose up')" "$N"
  restart_docker
  sleep 3
  want 'update-server is ended after the new server has started, then Docker starts anew: it is still on trial' \
    "$(state) $(pages)" "${NEW}trial shut"
  by_file
  want 'then by the guide' "$(state)" "$OLD"

  section 'replace is cut off while Docker puts the new container in the place of the old one'
  for signal in INT HUP TERM KILL; do
    fresh
    tell engine stop 8
    interrupt "$signal" "test -e $top/engine/asked" ./replace engine "$F"
    want "$signal: the old container was asked to stop, and still runs" "$reached $(look engine)" \
      'yes e:running:0 f:created:0 '
    has "$signal: the way back was named before anything began" "$W/out" "For going back: ./replace engine $E"
    for _ in $(seq 100); do
      case $(look engine) in *e:exited*) break ;; esac
      sleep 0.2
    done
    echo "Docker: \"compose up\" gets SIG$signal while it stops the old container of a service, which takes 8 s to end. The script ends with $code after $(tenths "$took") s. Then there is, as image:state:exit code: $(look engine)"
    want "$signal: how the script ends" "$code" "$([ "$signal" = KILL ] && echo 137 || echo 1)"
    want "$signal: the old container has ended as it was asked to, and the new one was made and never started" \
      "$(look engine)" 'e:exited:0 f:created:0 '
    if [ "$signal" = KILL ]; then
      restart_docker
      sleep 3
      echo "Docker: and after a restart of the daemon: $(look engine)"
      want 'KILL: a restart of the daemon changes nothing in that' "$(look engine)" 'e:exited:0 f:created:0 '
    else
      has "$signal: the way back is named" "$W/out" "Type now: ./replace engine $E"
    fi
    want "$signal: .env still names the old one" "$(in_env ENGINE)" e
    forget
    swap yes engine "$E"
    want "$signal: then the command for going back" "$? $(engine)" '0 yes e e'
    swap yes engine "$F"
    want "$signal: and the new one after that" "$? $(engine)" '0 yes f f'
  done
fi

# ---- The compose file of an installation, as Docker reads it and starts it ----

if [ "$part" = compose ]; then
  # And once more for this part alone, where the run has made an installation of its own.
  if [ "${GITHUB_ACTIONS:-}" != true ] || [ "${RUNNER_ENVIRONMENT:-}" != github-hosted ] || [ "$(id -u)" != 0 ]; then
    echo 'Only as root on a runner that GitHub hosts.'
    exit 2
  fi
  # The list in compose.jq, for what Compose prints. The lines of .env are what jq has around it,
  # and nothing else is.
  read_by_compose() {
    docker compose config --format json 2> "$W/out" |
      env -i PATH="$PATH" $(grep -E '^[A-Z_]+=' .env) jq -r --arg by compose -f "$from/compose.jq" 2>&1
  }
  # SERVICE: what Docker has made of its container, in one line.
  made() {
    docker inspect $(containers "$1") | jq -c '.[0] | [
      .Config.User, .HostConfig.ReadonlyRootfs, .HostConfig.CapDrop, .HostConfig.SecurityOpt, .HostConfig.Privileged,
      .HostConfig.Memory, .HostConfig.MemorySwap, .HostConfig.PidsLimit, .HostConfig.NanoCpus, .HostConfig.CpuShares,
      .HostConfig.OomScoreAdj, .HostConfig.RestartPolicy.Name, .HostConfig.NetworkMode, (.HostConfig.PortBindings | length),
      .HostConfig.LogConfig.Type, (.HostConfig.LogConfig.Config | to_entries | sort_by(.key) | map("\(.key)=\(.value)")),
      (.HostConfig.Ulimits | map("\(.Name) \(.Soft) \(.Hard)")),
      (.Mounts | map("\(.Destination) \(if .Type == "volume" then .Name else .Source end) \(if .RW then "written" else "read" end)") | sort),
      (.Config.Env | map(select(test("^RUSTERISK_(PHONES_)?NAME="))) | sort), (.HostConfig.Dns // [])]'
  }
  every='true,["ALL"],["no-new-privileges:true"],false'
  mb=1048576

  section 'The files of the machine'
  want 'systemd takes the file for tmpfiles' "$tmpfiles_end $tmpfiles_said" '0 '
  # Each folder and each file of a key, with its mode, owner and group.
  want 'and the folders and the files of the keys have the owners and modes that it names' \
    "$(stat -c '%a %u %g %n' /etc/rusterisk "$top" "$top"/{trial,copies,server,engine,tls,tls/phones,tls/web,certificates,certificates-state} /etc/rusterisk/{apns-key.p8,fcm-key.json,smtp-password,smtp-ca.pem} 2>&1 | tr '\n' ' ')" \
    "700 0 0 /etc/rusterisk 700 0 0 $top 755 0 0 $top/trial 700 0 0 $top/copies 700 10001 10001 $top/server 700 10002 10002 $top/engine 755 0 0 $top/tls 2750 10005 10004 $top/tls/phones 2750 10005 10003 $top/tls/web 700 10005 10005 $top/certificates 755 10005 10005 $top/certificates-state 400 10001 10001 /etc/rusterisk/apns-key.p8 400 10001 10001 /etc/rusterisk/fcm-key.json 400 10001 10001 /etc/rusterisk/smtp-password 400 10001 10001 /etc/rusterisk/smtp-ca.pem "
  # The unit and its small script, put where the guide puts them.
  install -m 0700 "$from/machine/machine-id" /etc/rusterisk/machine-id
  install -m 0644 "$from/machine/rusterisk-machine.service" /etc/systemd/system/rusterisk-machine.service
  systemctl daemon-reload
  want 'systemd finds nothing wrong with the unit that writes the ID of the machine' \
    "$(systemd-analyze verify /etc/systemd/system/rusterisk-machine.service 2>&1 | grep rusterisk-machine)" ''
  systemctl start rusterisk-machine.service
  want 'the unit ends well' "$? $(systemctl is-active rusterisk-machine.service)" '0 active'
  if [ -e /sys/class/dmi/id/product_uuid ]; then
    firmware=$(tr -d '[:space:]' < /sys/class/dmi/id/product_uuid)
  else
    firmware=none
  fi
  if [[ $firmware =~ ^[0Ff-]+$ ]]; then firmware=none; fi      # such an ID is printed on more than one machine
  # Whether it is the same, and not the ID itself, which is nobody's business.
  want 'the ID that this machine has in its firmware is in /run/rusterisk/machine, for everybody to read' \
    "$(stat -c '%a %u' /run/rusterisk/machine 2>&1) $([ -n "$firmware" ] && [ "$(cat /run/rusterisk/machine)" = "$firmware" ] && echo the-same || echo another)" \
    '644 0 the-same'
  want 'and systemd runs it before Docker' \
    "$(systemctl show --property Before --value rusterisk-machine.service | tr ' ' '\n' | grep -c '^docker.service$')" 1
  # The setting of the system, put where the guide puts it.
  install -m 0644 "$from/machine/sysctl.conf" /etc/sysctl.d/rusterisk.conf
  want 'the system takes the file for sysctl, so that the engine gets the buffer for sending that it asks for' \
    "$(sysctl -p /etc/sysctl.d/rusterisk.conf 2>&1 | tr '\n' ' ')$(sysctl -n net.core.wmem_max 2>&1)" \
    'net.core.wmem_max = 1048576 1048576'
  # What a start of the machine does with it: another value first, and a file of this run with a
  # lower name and a third value. Then systemd reads the files of the system in their order, and
  # sets this one only. The file of the run goes again.
  sysctl -q -w net.core.wmem_max=524288
  between=$(sysctl -n net.core.wmem_max 2>&1)
  echo 'net.core.wmem_max = 262144' > /etc/sysctl.d/00-rusterisk-run.conf
  /usr/lib/systemd/systemd-sysctl --prefix=/net/core/wmem_max || echo "systemd-sysctl ended with $?."
  rm -f /etc/sysctl.d/00-rusterisk-run.conf
  want 'and systemd sets it again as at a start of the machine, after the other files of the system' \
    "$between $(sysctl -n net.core.wmem_max 2>&1)" '524288 1048576'

  section 'What Compose reads from the compose file of an installation'
  fresh
  cmp -s "$from/compose.yaml" compose.yaml
  want 'the compose file of this installation is deploy/compose.yaml as it is' $? 0
  docker compose config --quiet > "$W/out" 2>&1
  want 'Compose takes it with a .env that has the four images, the place of the machine and a name' $? 0
  want 'what Compose reads from it is what the list has, and nothing else' "$(read_by_compose)" ''
  if [ -n "$(read_by_compose)" ]; then
    echo '       What Compose prints for it:'
    docker compose config --format json | jq -c . | sed 's/^/       | /'
  fi
  printf '%s\n' RUSTERISK_PHONES_NAME=phones.pbx.example RUSTERISK_URL=https://pbx.example \
    RUSTERISK_LOCAL_NETS=10.8.0.0/24 RUSTERISK_EXTERNAL_ADDRESS=198.51.100.7 RUSTERISK_WARNING_MAIL=sam@pbx.example \
    RUSTERISK_LOG=debug >> .env
  want 'and so it is with more lines in .env' "$(read_by_compose)" ''
  printf 'services:\n  web:\n    privileged: true\n' > compose.override.yaml
  want 'a second file that lies beside it is not read, because .env names the one that counts' "$(read_by_compose)" ''
  sed -i '/^COMPOSE_FILE=/d' .env
  want 'without that line Compose reads it, and the list finds what it adds' \
    "$(read_by_compose)" 'services > web > privileged is true, and the list does not name it'
  rm compose.override.yaml
  fresh
  sed -i '/^RUSTERISK_PLACE=/d' .env
  docker compose config --quiet > "$W/out" 2>&1
  end=$?
  want 'without the place of the machine Compose takes no command' "$([ $end != 0 ] && echo refused)" refused
  has 'and Docker names the line' "$W/out" RUSTERISK_PLACE
  fresh
  sed -i '/^WEB_IMAGE=/d' .env
  docker compose config --quiet > "$W/out" 2>&1
  end=$?
  want 'without the image of one service Compose takes no command' "$([ $end != 0 ] && echo refused)" refused
  has 'and Docker names the service' "$W/out" web

  section 'What Docker starts from it'
  fresh
  echo RUSTERISK_PHONES_NAME=phones.pbx.example >> .env
  docker compose rm -sf server engine > /dev/null 2>&1
  start server
  start engine
  start web
  start phones
  want 'all four services run, and Docker calls each of them healthy' \
    "$(of server) $(of engine) $(of web) $(of phones)" 'yes o yes e yes h yes h'
  limits=$(docker info --format '{{.SwapLimit}}')
  echo "Docker: on this machine it can limit swap: $limits."
  want 'this machine can limit swap, so that the limit is seen' "$limits" true
  want 'the engine, as Docker has made it' "$(made engine)" \
    "[\"10002:10002\",$every,$((512 * mb)),$((512 * mb)),64,0,0,-900,\"unless-stopped\",\"host\",0,\"json-file\",[\"max-file=3\",\"max-size=10m\"],[\"core 0 0\"],[\"/run/apps rusterisk_apps written\",\"/run/engine rusterisk_run written\",\"/run/phones rusterisk_phones written\",\"/run/rusterisk /run/rusterisk read\",\"/var/lib/engine /var/lib/rusterisk/engine written\",\"/voicemail /var/lib/rusterisk/voicemail written\"],[\"RUSTERISK_PHONES_NAME=phones.pbx.example\"],[]]"
  want 'the front for desk phones' "$(made phones)" \
    "[\"10004:10004\",$every,$((128 * mb)),$((128 * mb)),64,1000000000,0,-900,\"unless-stopped\",\"rusterisk_phones\",0,\"json-file\",[\"max-file=5\",\"max-size=10m\"],[\"core 0 0\"],[\"/problem rusterisk_problem-phones written\",\"/run/phones rusterisk_phones read\",\"/tls /var/lib/rusterisk/tls/phones read\"],[\"RUSTERISK_PHONES_NAME=phones.pbx.example\"],[\"127.0.0.1\"]]"
  want 'the front for pages' "$(made web)" \
    "[\"10003:10003\",$every,$((128 * mb)),$((128 * mb)),64,1000000000,0,300,\"unless-stopped\",\"rusterisk_web\",0,\"json-file\",[\"max-file=3\",\"max-size=10m\"],[\"core 0 0\"],[\"/problem rusterisk_problem-web written\",\"/run/apps rusterisk_apps read\",\"/run/web rusterisk_web read\",\"/tls /var/lib/rusterisk/tls/web read\"],[\"RUSTERISK_NAME=pbx.example\",\"RUSTERISK_PHONES_NAME=phones.pbx.example\"],[\"127.0.0.1\"]]"
  want 'the server' "$(made server)" \
    "[\"10001:10001\",$every,$((512 * mb)),$((512 * mb)),1024,1000000000,256,500,\"unless-stopped\",\"rusterisk_server\",0,\"json-file\",[\"max-file=3\",\"max-size=10m\",\"mode=non-blocking\"],[\"core 0 0\"],[\"/certificates-state /var/lib/rusterisk/certificates-state read\",\"/data /var/lib/rusterisk/server written\",\"/problem/phones rusterisk_problem-phones read\",\"/problem/web rusterisk_problem-web read\",\"/run/engine rusterisk_run read\",\"/run/rusterisk /run/rusterisk read\",\"/run/secrets/apns-key /etc/rusterisk/apns-key.p8 read\",\"/run/secrets/fcm-key /etc/rusterisk/fcm-key.json read\",\"/run/secrets/smtp-ca /etc/rusterisk/smtp-ca.pem read\",\"/run/secrets/smtp-password /etc/rusterisk/smtp-password read\",\"/run/web rusterisk_web written\",\"/trial /var/lib/rusterisk/trial read\",\"/voicemail /var/lib/rusterisk/voicemail read\"],[\"RUSTERISK_NAME=pbx.example\",\"RUSTERISK_PHONES_NAME=phones.pbx.example\"],[]]"
  # Docker writes into /etc/resolv.conf of a container whom it asks for a name that it does not know.
  asks() { docker compose exec -T "$1" sed -n 's/^# ExtServers: //p' /etc/resolv.conf < /dev/null 2>&1; }
  want 'for a name, Docker asks nobody outside the front for pages' "$(asks web)" '[127.0.0.1]'
  want 'nor outside the front for desk phones' "$(asks phones)" '[127.0.0.1]'
  others=$(asks server)
  want "for the server it asks somebody else, so this look sees the difference: $others" \
    "$(case "$others" in '' | '[127.0.0.1]') echo no ;; '['*']') echo yes ;; *) echo no ;; esac)" yes
  want 'no port of the machine leads to a front' \
    "$(docker ps --format '{{.Ports}}' --filter label=com.docker.compose.project=rusterisk | tr -d '\n')" ''
  # shellcheck disable=SC2016
  want 'the server has each key as a file of its own, which it can read and which is empty' \
    "$(docker compose exec -T server sh -c 'cd /run/secrets && for f in *; do printf "%s %s " "$f" "$(wc -c < "$f")"; done' < /dev/null 2>&1)" \
    'apns-key 0 fcm-key 0 smtp-ca 0 smtp-password 0 '
  want 'the volume of a socket is in memory, small, and nothing in it can be started' \
    "$(docker compose exec -T server cat /proc/mounts < /dev/null |
      awk '$2 == "/run/web" { print $3; n = split($4, o, ","); for (i = 1; i <= n; i++) print o[i] }' |
      grep -xE 'tmpfs|nosuid|nodev|noexec|size=64k|mode=755|uid=10001|gid=10001' | sort | tr '\n' ' ')" \
    'gid=10001 mode=755 nodev noexec nosuid size=64k tmpfs uid=10001 '
  want 'each bridge has the network that the file names' \
    "$(for n in phones web server; do docker network inspect "rusterisk_$n" --format '{{range .IPAM.Config}}{{.Subnet}}{{end}}'; done | tr '\n' ' ')" \
    '198.18.0.0/28 198.18.0.16/28 198.18.0.32/28 '

  section 'What leaves a bridge'
  # A machine of ours outside this one: a network of its own at the end of a cable, with a listener.
  # It knows no way back to a network that is not its own, as nobody on the internet knows one to
  # the networks of the bridges.
  #
  # Its names are ours. What is there already under one of them is not ours: then this look makes
  # nothing more. It takes away only what it has made itself, and that after a stop as well.
  outside_made=
  listener=
  outside_make() {
    ip netns add rusterisk-outside || return 1
    outside_made=network
    ip link add rusterisk-out0 type veth peer name rusterisk-out1 netns rusterisk-outside || return 1
    outside_made='network cable'
    ip addr add 192.0.2.1/30 dev rusterisk-out0 && ip link set rusterisk-out0 up &&
      ip -n rusterisk-outside addr add 192.0.2.2/30 dev rusterisk-out1 &&
      ip -n rusterisk-outside link set rusterisk-out1 up
  }
  outside_away() {
    [ -z "$listener" ] || kill "$listener" 2> /dev/null
    case $outside_made in *cable) ip link del rusterisk-out0 2> /dev/null ;; esac
    case $outside_made in network*) ip netns del rusterisk-outside 2> /dev/null ;; esac
    outside_made=
    listener=
  }
  trap outside_away EXIT
  trap 'exit 1' INT TERM HUP
  outside_make
  outside_ready=$?
  want 'a network of its own stands beside the machine, under names that nothing else here has' \
    "$outside_ready $outside_made" '0 network cable'
  if [ "$outside_ready" = 0 ]; then
    install -d -m 0755 "$W/outside"
    (cd "$W/outside" && exec ip netns exec rusterisk-outside python3 -m http.server 8080 --bind 192.0.2.2 > /dev/null 2>&1) &
    listener=$!
    for _ in $(seq 50); do
      if curl --silent --output /dev/null --max-time 1 http://192.0.2.2:8080/; then break; fi
      sleep 0.2
    done
    # SERVICE: whether a connection from its container to that machine gets an answer within 3 s.
    # Only one that has waited for its 3 s counts as none. Whatever else went wrong is printed.
    out() {
      local said
      if said=$(docker compose exec -T "$1" wget -q -T 3 -O /dev/null http://192.0.2.2:8080/ < /dev/null 2>&1); then
        echo answer
      else
        case $said in *'timed out'*) echo none ;; *) echo "not asked: $said" ;; esac
      fi
    }
    want 'this machine gets an answer from the one outside' \
      "$(curl --silent --output /dev/null --max-time 3 http://192.0.2.2:8080/ && echo answer || echo none)" answer
    want 'a connection that the server opens to it gets an answer' "$(out server)" answer
    want 'one that the front for pages opens gets none' "$(out web)" none
    want 'one that the front for desk phones opens gets none' "$(out phones)" none
    want 'and the machine outside still answers the server' "$(out server)" answer
  fi
  outside_away
  want 'at the end of the look the network beside the machine is gone, and its cable' \
    "$(ip netns list 2>&1 | grep -c '^rusterisk-outside') $(ip link show rusterisk-out0 2>&1 | grep -c '^[0-9]*: rusterisk-out0')" '0 0'
  trap - EXIT INT TERM HUP
  section 'A folder or a file that is missing'
  docker compose rm -sf server > /dev/null 2>&1
  rmdir "$top/trial"
  docker compose up -d --no-deps server > "$W/out" 2>&1
  end=$?
  want 'Docker does not start the server without the folder of a trial' "$([ $end != 0 ] && echo refused)" refused
  want 'and does not make that folder' "$([ -e "$top/trial" ] && echo made || echo none)" none
  docker compose rm -sf server > /dev/null 2>&1
  install -d -m 0755 "$top/trial"
  rm /etc/rusterisk/smtp-ca.pem
  docker compose up -d --no-deps server > "$W/out" 2>&1
  end=$?
  want 'nor without the file of a key' "$([ $end != 0 ] && echo refused)" refused
  want 'and it makes neither that file nor a folder in its place' "$([ -e /etc/rusterisk/smtp-ca.pem ] && echo made || echo none)" none
  docker compose rm -sf server > /dev/null 2>&1
  install -m 0400 -o 10001 -g 10001 /dev/null /etc/rusterisk/smtp-ca.pem
  rm -rf /run/rusterisk
  docker compose up -d --no-deps --wait server > "$W/out" 2>&1
  want 'without the folder of the ID of the machine it starts' "$? $(of server)" '0 yes o'
  want 'and Docker has made that folder' "$([ -d /run/rusterisk ] && echo made || echo none)" made
  docker compose rm -sf engine > /dev/null 2>&1
  rm -rf /run/rusterisk
  docker compose up -d --no-deps --wait engine > "$W/out" 2>&1
  want 'and so does the engine' "$? $(of engine)" '0 yes e'

  section 'The three scripts on it'
  fresh
  start web
  export RUSTERISK_NAME=other.example COMPOSE_FILE=other.yaml
  swap yes web "$I"
  end=$?
  unset RUSTERISK_NAME COMPOSE_FILE
  want 'replace web, with another name of the site and another compose file in the shell' $end 0
  want 'the new front runs, and .env names it' "$(of web) $(in_env WEB)" 'yes i i'
  want 'and it has the name that .env says' \
    "$(docker inspect --format '{{range .Config.Env}}{{println .}}{{end}}' $(containers web) | grep '^RUSTERISK_NAME=')" \
    'RUSTERISK_NAME=pbx.example'
  swap yes engine "$F"
  want 'replace engine' $? 0
  want 'the new engine runs, and .env names it' "$(engine)" 'yes f f'
  update
  want 'update-server' $? 0
  want 'the new server is on trial' "$(state)" "${NEW}trial"
  want 'its pages are shut' "$(pages)" shut
  back
  want 'back-server' $? 0
  want 'it leads back' "$(state)" "$OLD"
  want 'the pages are open' "$(pages)" open
fi

if [ "$part" = update-server ] || [ "$part" = back-server ]; then
  want 'no other service was touched' "$(started engine)" "$other"
fi
if [ "$part" = docker ] && [ $bad != 0 ]; then
  echo 'If only what Docker did has changed, look first at the versions in the last line.'
fi
echo "$ok checks right, $([ $bad = 0 ] && echo none || echo some) wrong, with Docker $(docker version \
  --format '{{.Server.Version}}'), Compose $(docker compose version --short) and bash $BASH_VERSION, after $SECONDS s"
exit $bad
