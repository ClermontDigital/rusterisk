#!/bin/bash
# ./try.sh          Tries the three scripts beside it with stand-ins for docker, flock, sync, ln, cp and sleep, in a new empty folder.
#                   All is right here does not mean that they may be used: they have never run with the real server and the real engine.
# ./try.sh breaks   Takes each rule out once, in a copy, and expects that the same checks notice it.
# ./try.sh breaks replace       Only the rules of one file: update-server, back-server, replace, real/run.sh, compose.yaml, compose.jq or example.env.
#                               Several files are one word: ./try.sh breaks 'compose.yaml compose.jq example.env'
# ./try.sh breaks replace 2/3   Of those, every third one from the second on, so that several machines can share the work.
# shellcheck disable=SC2012,SC2016,SC2030,SC2031
# SC2030 and SC2031: a stand-in that is in front for one check only is meant so. Older releases of shellcheck name them where newer ones say nothing.
# They run in the bash that runs this. Says WRONG if the way that a script names does not lead to a good end.
here=$(cd "$(dirname "$0")" && pwd); from=${FROM:-$here}; nl=$'\\\n'   # nl: a new line in what sed puts in, for every sed
exec < /dev/null; top=$(mktemp -d "${TMPDIR:-/tmp}/try.XXXXXX") || exit 1; test -n "$top" || exit 1; trap 'rm -rf "${top:?}"' EXIT; bad=0; ok=0

if [ "${1:-}" = breaks ]; then
  n=0; met=0; whose=${2:-}; share=${3:-1/1}
  case $share in [1-9]/[1-9]) ;; *) echo 'Which share of them: 1/1, 1/2, 2/2, 1/3 ...'; exit 2 ;; esac
  broken() {   # WHAT SCRIPT SED
    if [ -n "$whose" ]; then case " $whose " in *" $2 "*) ;; *) return ;; esac; fi
    met=$((met+1)); if [ $(((met - 1) % ${share#*/})) != $((${share%/*} - 1)) ]; then return; fi
    n=$((n+1)); c=$top/b$n; mkdir -p "$c/real" "$c/machine"; cp "$here/update-server" "$here/back-server" "$here/replace" "$here/compose.yaml" "$here/compose.jq" "$here/example.env" "$c"; cp "$here/real/run.sh" "$c/real"; cp "$here"/machine/* "$c/machine"; cp "$here/GUIDE.md" "$c"
    sed -e "$3" "$here/$2" > "$c/$2"
    if cmp -s "$here/$2" "$c/$2"; then echo "WRONG  nothing was broken: $1"; bad=1; return; fi
    case $2 in   # what is left has to be a script, a YAML file or a list still: a break that is found only because nothing can read the file shows nothing
      *.yaml) ruby -ryaml -e 'YAML.safe_load(STDIN.read, aliases: true)' < "$c/$2" > /dev/null 2>&1 ;; *.jq) jq -n --arg by file -f "$c/$2" > /dev/null 2>&1 ;; *.json) jq . "$c/$2" > /dev/null 2>&1 ;; *.env|*.conf|*.service|*.md) ;; *) "$BASH" -n "$c/$2" ;;
    esac || { echo "WRONG  does not run: $1"; bad=1; return; }
    if first=$(FROM=$c QUICK=1 ONLY=$2 "$BASH" "$here/try.sh"); then echo "WRONG  not noticed: $2: $1"; bad=1
    else echo "noticed  $2: $1   <- $(echo "$first" | sed -n 's/^WRONG *//p' | head -1 | cut -c1-90)"; fi
  }
  broken 'nobody looks at compose.yaml and .env before the server is stopped' update-server '/^usage=\$next; next=.Nothing was changed. compose.yaml or .env is not right/d'
  broken 'any name counts as an image' update-server '/^\[\[/d'
  broken 'a second trial over the first' update-server '/^test ! -e "\$trial"/d'
  broken 'needs the registry for an image that is here' update-server 's/^docker image inspect.*|| //'
  broken 'a journal that is not empty' update-server '/^if test -s "\$data\/rusterisk.db-journal"; then/d'
  broken 'a journal that is not empty stops without a word about it' update-server 's/^\(if test -s "\$data\/rusterisk.db-journal"; then\) echo [^;]*;/\1/'
  broken 'a journal that comes again has no log to look at' update-server 's/ next="\$next   If this comes again: docker compose logs server";//'
  broken 'a journal of the other kind' update-server '/db-wal/d'
  broken 'copies of last month stay' update-server 's/ "\${copies:?}"\/{before.db,after.db,after.db-journal,image,trial}$//'
  broken 'the older copies go before the check' update-server 's/^made=yes; rm -f "\${copies:?}\/next.db"/rm -f "${copies:?}"\/{before.db,after.db,after.db-journal,image,trial}; &/'
  broken 'the copy that counts is made after the check' update-server 's/^mv "\$copies\/next.db" /cp -a "$data\/rusterisk.db" /'
  broken 'the check gets the copy that counts' update-server 's/^cp -a "\$copies.*/ln -s "$copies\/next.db" "$data\/before.new"/'
  broken 'the spoiled copy stays beside the database' update-server 's/^rm -f "\${data:?}"\/{before.new,before.new-journal} /rm -f /'
  broken 'trial is a file of its own' update-server 's/^ln .*/touch "$trial"; sync/'
  broken 'the new image is named before trial is there' update-server '/^docker compose stop/s/^/sed -i.b "s|^SERVER_IMAGE=.*|SERVER_IMAGE=$new|" .env; /'
  broken 'the advice does not look at trial' update-server 's/^  if test ! -e "\$trial"; then/  if true; then/'
  broken 'a second update names only the way back' update-server 's/^  elif test -n "\$made"; then/  elif true; then/'
  broken 'an update that has stopped offers to open the pages' update-server 's/^  elif test -n "\$made"; then/  elif false; then/'
  broken 'a refusal names a command' update-server 's/case \$BASH_COMMAND in false) echo "STOPPED at line \$LINENO\." ;; \*) \(echo "STOPPED at line \$LINENO: \$BASH_COMMAND"\) ;; esac/\1/'
  broken 'a server that may still be at it is called stopped' update-server 's/is stopped or is being stopped, its data is as it was/is stopped, its data is as it was/'
  broken 'a stop leaves its copies behind' update-server 's/^made=yes; //'
  broken '.env is renamed before it is saved' update-server 's/> .env.new; sync; mv/> .env.new; mv/'
  broken 'a variable of the shell counts' update-server '/^unset/d'
  broken 'a setting of the shell counts' update-server 's/ "\${!RUSTERISK_@}"//'
  broken 'what the shell says about Compose counts' update-server 's/ "\${!COMPOSE_@}"//'
  broken 'Docker is not told which compose file counts' update-server 's/; export COMPOSE_FILE=compose\.yaml//'
  broken 'nobody looks whether the engine has a site' update-server '/^test "\$code"/d'
  broken 'a call to 000 stops an update of the server' update-server 's/ || test "\$code" = 9 .*//'
  broken 'the image that runs is an update' update-server '/^if grep -qxF "SERVER_IMAGE/d'
  broken 'an engine with another site is good during a call to 000' update-server 's/ || test "\$code" = 9 / || test "$code" = 9 || test "$code" = 10 /'
  broken 'nobody says that it is the image from before the last update' update-server '/^if test -s "\$copies\/before.db" \&\& /d'
  broken 'it names a copy that has gone' update-server 's/^if test -s "\$copies\/before.db" \&\& /if /'
  broken 'the wrong advice for a journal of the other kind' update-server 's/ next=.The database has a journal[^;]*;//'
  broken 'calls takes what is typed' update-server 's/ < \/dev\/null || code/ || code/'
  broken 'the language of the machine counts' update-server 's/ export LC_ALL=C;//'
  broken 'what it writes is open to others' update-server 's/ umask 077;//'
  broken 'the check may touch a second service' update-server 's/run --rm --no-deps/run --rm/'
  broken 'the new server may touch a second service' update-server 's/up -d --no-deps/up -d/'
  broken 'the advice may touch a second service' update-server 's/restart --no-deps/restart/'
  broken 'the server gets less than 30 s to end' update-server 's/^docker compose stop -t 30 /docker compose stop /'
  broken 'the advice gives the server less than 30 s to end' update-server 's/restart --no-deps -t 30 server/restart --no-deps server/'
  broken 'the advice does not wait until the server has ended' update-server '/^made=yes/,$!s/^\(next=.The old server is stopped or is being stopped, its data is as it was. Type: \)docker compose restart --no-deps -t 30 server/\1docker compose start server/'
  broken 'nobody asks Docker whether the new server is healthy' update-server '/^healthy server || false$/d'
  broken 'the wait for a healthy server has no end' update-server 's/ --wait-timeout 180//'
  broken 'nobody waits for a healthy server' update-server 's/ --wait --wait-timeout/ --wait-timeout/'
  broken 'a second update-server works beside the first' update-server '/^lock  *#/d'
  broken 'any trial counts' back-server 's/^ours() .*/ours() { test -e "$trial"; }/'
  broken 'restore without yes' back-server 's/; test "\$answer" = yes$//'
  broken 'the question of restore waits for ever' back-server 's/^  began=\$SECONDS; read -t 300 -rp /  began=$SECONDS; read -rp /'
  broken 'the question of restore ends after its time without a word about that' back-server 's/ -lt 300 || next=.Nothing was changed. The question waits for 5 minutes[^;]*; false; }/ -lt 300; false; }/'
  broken 'the line of the question of restore is not ended when nobody answers' back-server 's/{ test ! -t 0 || echo >&2; test /{ test /'
  broken 'restore without the mark' back-server 's/rm -f "\${data:?}\/machine" /rm -f /'
  broken 'the mark comes last' back-server 's/^  rm -f "\${data:?}\/machine" .*/  rm -f "${trial:?}"/; s/^rm "\${trial:?}"; sync/&; test "$how" != restore || rm -f "${data:?}\/machine"/'
  broken 'any word counts as nothing' back-server '/^test -z "\$how"/d'
  broken 'goes on without a copy' back-server '/^test -s "\$copies\/before.db" ||/d'
  broken 'the journal of the newer database stays' back-server '/db-journal"; then mv/d'
  broken 'a database that the new server has deleted' back-server 's/; else touch "\$copies\/after.db"//'
  broken 'the new server is not removed first' back-server '/^docker compose rm/d'
  broken 'the image is not put back' back-server '/^{ grep/d'
  broken 'the pages open before the old server is there' back-server 's/^docker compose up.*/rm -f "${trial:?}"; &/; s/^rm "/rm -f "/'
  broken '.env is renamed before it is saved' back-server 's/> .env.new; sync; mv/> .env.new; mv/'
  broken 'a variable of the shell counts' back-server '/^unset/d'
  broken 'a setting of the shell counts' back-server 's/ "\${!RUSTERISK_@}"//'
  broken 'what the shell says about Compose counts' back-server 's/ "\${!COMPOSE_@}"//'
  broken 'Docker is not told which compose file counts' back-server 's/; export COMPOSE_FILE=compose\.yaml//'
  broken 'the same advice for everything' back-server 's/^next=.*/next="Nothing is lost. Run the same command again."/; s/^gone=.*/gone="Nothing is lost. Run the same command again."/'
  broken 'a copy that no trial was made for' back-server '/^  if grep -qxFf/d'
  broken 'a copy of an update that never started its server is said to have gone' back-server 's/^\(  if grep -qxFf "\$copies\/image" .env; then\) next=[^;]*;/\1/'
  broken 'the stop for a trial that update-server did not make names another line' back-server 's/^ours || false$/ours/'
  broken 'nobody looks whether the engine has the site again' back-server '/^test "\$code"/d'
  broken 'the log is not named' back-server 's/   If this comes again: docker compose logs server"$/"/'
  broken 'a server that did not come up gets the advice of the line before' back-server '/^next="The old server did not come up/d'
  broken 'without a database it names a command that does nothing' back-server 's/^next=.The server has no database any more[^;]*;/next=$gone;/'
  broken 'nobody says what the record does not have' back-server '/^echo .Calls to 000 since the update/d'
  broken 'the pages open before the engine has the site again' back-server 's/^code=0;/rm -f "${trial:?}"; &/; s/^rm "/rm -f "/'
  broken 'a call to 000 stops going back' back-server 's/ || test "\$code" = 9 .*//'
  broken 'calls takes what is typed' back-server 's/ < \/dev\/null || code/ || code/'
  broken 'the language of the machine counts' back-server 's/ export LC_ALL=C;//'
  broken 'without yes it says that the copy has gone' back-server 's/^  next=.Nothing was changed\..; when=/  when=/'
  broken 'what it writes is open to others' back-server 's/ umask 077;//'
  broken 'the old server may touch a second service' back-server 's/up -d --no-deps/up -d/'
  broken 'nobody asks Docker whether the old server is healthy' back-server '/^healthy server || false$/d'
  broken 'the wait for a healthy server has no end' back-server 's/ --wait-timeout 180//'
  broken 'nobody waits for a healthy server' back-server 's/ --wait --wait-timeout/ --wait-timeout/'
  broken 'back-server works beside another of the scripts' back-server '/^lock  *#/d'
  broken 'restore keeps the lock while it waits for its yes' back-server 's/; flock -u 9  *#.*$//'
  broken 'restore does not take the lock again after the yes' back-server 's/^  lock; next=/  next=/'
  broken 'restore does not look again after the yes at what it has read' back-server 's/; ! ours || false; test -s "\$copies\/before.db"; test -s "\$copies\/image"; test "\$(date -r "\$copies\/before.db")" = "\$when"; ! grep -qxFf "\$copies\/image" .env || false$//'
  broken 'nobody looks at compose.yaml and .env before the new server is removed' back-server '/^usage=\$next; next=.Nothing was changed. compose.yaml or .env is not right/d'
  broken 'nobody looks at compose.yaml and .env before the question' replace '/^usage=\$next; next=.Nothing was changed. compose.yaml or .env is not right/d'
  broken 'it goes on with a compose.yaml or .env that is not right' replace 's/; docker compose config --quiet; next=\$usage /; docker compose config --quiet || true; next=$usage /'
  broken 'any service' replace '/^case \$service in engine|phones/d'
  broken 'any name counts as an image' replace '/^\[\[/d'
  broken 'needs the registry for going back' replace 's/^docker image inspect.*|| //'
  broken 'a call to 000 before the question' replace 's/^\(next=.*000 is up\..;\) ! held || false;/\1/'
  broken 'a call to 000 during the question' replace 's/^\(ask; next=.*\); ! held || false$/\1/'
  broken 'a number of Docker counts as an answer' replace 's/ \*) code=1; site=1 ;;/ *) site=$code ;;/'
  broken 'an engine that says that it does not have the site counts as one that nobody knows of' replace 's/ 10|11) site=11 ;;/ 10) site=11 ;;/'
  broken 'an engine that does not have the site gets the words for one that nobody knows of' replace 's/ 11) echo .The engine does not have the site of this server\.. ;;//'
  broken 'nobody knows any more after the question' replace '/^test "\$cuts" = no || test "\$site" = "\$known" /d'
  broken 'somebody knows again after the question' replace 's/^test "\$cuts" = no || test "\$site" = "\$known" /test "$cuts" = no || test "$site" = 0 || test "$known" != 0 /'
  broken 'one that does not run waits for what calls says after the question' replace 's/^test "\$cuts" = no || test "\$site" = "\$known" /test "$site" = "$known" /'
  broken 'the same, and the engine has another site' replace 's/case \$code in 9|10) runs/case $code in 9) runs/'
  broken 'the old one comes back during a call to 000' replace 's/^\(  next="A call to 000 is up, so [^;]*\); ! held || false$/\1/'
  broken 'a new engine that is not healthy is not asked about' replace 's/ || { test "\$ok" = no && runs; }; }/; }/'
  broken 'calls is asked about an engine of which nothing runs' replace 's/ || { test "\$ok" = no && runs; }; }/ || test "$ok" = no; }/'
  broken 'calls is asked twice after the swap' replace 's/^  next="Nobody can say/  ask; &/'
  broken 'calls is asked about the other services after the swap' replace 's/^code=0; if test "\$service" = engine && { { /code=0; if { { /'
  broken 'a new engine is kept when nobody can say whether it has the site' replace 's/{ test "\$code" = 0 || test "\$code" = 9; }/{ test "$code" != 10 \&\& test "$code" != 11; }/'
  broken 'calls takes what is typed' replace 's/ < \/dev\/null || code/ || code/'
  broken 'the language of the machine counts' replace 's/ export LC_ALL=C;//'
  broken 'goes on without yes' replace 's/; test "\$answer" = yes$//'
  broken 'the question waits for ever' replace 's/^began=\$SECONDS; read -t 300 -rp /began=$SECONDS; read -rp /'
  broken 'the question ends after its time without a word about that' replace 's/ -lt 300 || next=.Nothing was changed. The question waits for 5 minutes[^;]*; false; }/ -lt 300; false; }/'
  broken 'the line of the question is not ended when nobody answers' replace 's/{ test ! -t 0 || echo >&2; test /{ test /'
  broken 'the question does not name the hour' replace 's/Not within an hour after a call to 000. //'
  broken '.env names an image that has not worked yet' replace 's/^if use/sed -i.b "s|^$name=.*|$name=$new|" .env; if use/'
  broken 'the old one does not come back' replace 's/ use "\$old" || { next="The old one does not work either[^}]*}; echo / echo /'
  broken 'an engine without a site is good' replace 's/^code=0; if test "\$service" = engine .*; then ask; fi/code=0/'
  broken 'the way back is not named at the start' replace 's/; else echo "For going back: \$back"; fi$/; fi/'
  broken 'a way back is named to the image that .env names' replace 's/^if test "\$new" = "\$old"; then echo "This is the image[^;]*; else \(echo "For going back: \$back"\); fi$/\1/'
  broken 'the way back is not named at a stop' replace '/^next="\$service may/d'
  broken '.env is renamed before it is saved' replace 's/> .env.new; sync; mv/> .env.new; mv/'
  broken 'the image is not handed over' replace 's/env "\$name=\$1" docker/docker/'
  broken 'what it writes is open to others' replace 's/ umask 077;//'
  broken 'a second service may be touched' replace 's/up -d --no-deps/up -d/'
  broken 'the wait for a healthy one has no end' replace 's/ --wait-timeout 60//'
  broken 'nobody waits for a healthy one' replace 's/ --wait --wait-timeout/ --wait-timeout/'
  broken 'an old one that runs is started anew' replace 's/up -d --no-deps/up --force-recreate -d --no-deps/'
  broken 'the old one comes back when Docker does not answer after the 12 s' replace 's/ ! now=\$(is) || test / now=$(is) \&\& test /'
  broken 'what Docker does not say counts as good' replace 's/ && id=\$(docker compose ps --quiet "\$service") && / \&\& { id=$(docker compose ps --quiet "$service") || id=engine; } \&\& /'
  broken 'every service gets the words of the engine' replace 's/^  case \$service in engine) echo .This ends.*/  echo "This ends every call that is up."/'
  broken 'every service gets the test of the engine' replace 's/^case \$service in engine) echo "Let two phones call.*/echo "Let two phones call each other. If they do not hear each other: $look"/'
  broken 'the image that .env names is taken for a new one' replace 's/^  if test "\$new" != "\$old"; then /  if true; then /'
  broken 'the way back ends with a line that says STOPPED' replace 's/ echo .The old one runs again\..; if test -n "\$unasked"; then echo "\$unasked"; fi; exit 1; fi$/ next="The old one runs again."; false; fi/'
  broken 'a refusal names a command' replace 's/case \$BASH_COMMAND in false) echo "STOPPED at line \$LINENO\." ;; \*) \(echo "STOPPED at line \$LINENO: \$BASH_COMMAND"\) ;; esac/\1/'
  broken 'nobody looks at the image that Docker has started' replace 's/{ \[\[ "\$was" == \*" \$image" \]\] || /{ true || /'
  broken 'a good end of certificates says nothing' replace 's/ \*) echo "The new certificates runs[^;]*;;//'
  broken 'nobody asks Docker whether the new one is healthy' replace 's/ && good && stays; }$/ \&\& stays; }/'
  broken 'nobody looks at the time of the start' replace 's/{{.State.StartedAt}}/since/'
  broken 'no health check counts as good for every service' replace 's/== .certificates running none .\* \]\]/== *" running none "* ]]/'
  broken 'a call to 000 refuses a swap that cuts nothing' replace 's/case \$code in 9|10) runs ;;/case $code in 9|10) ;;/'
  broken 'nobody looks again' replace 's/ && stays; }$/; }/'
  broken 'it looks again at once' replace 's/^stays() { sleep 12; /stays() { /'
  broken 'the old engine comes back when nobody can say whether a call to 000 is up on the new one' replace 's/; test "\$ok \$code" != .yes 1. || false$//'
  broken 'new phones that Docker does not call healthy stay while a call to 000 is up' replace 's/if test "\$service" = engine && { { test "\$ok" = yes && { test "\$known" = 0 || test "\$cuts" = no; }; } || { test "\$ok" = no && runs; }; }/if { test "$service" = engine \&\& test "$ok" = yes \&\& { test "$known" = 0 || test "$cuts" = no; }; } || { test "$ok" = no \&\& runs; }/'
  broken 'the engine that .env names is started once more though Docker calls it healthy' replace '/^  if test "\$ok \$new" = "yes \$old"; then next=.The engine runs/d'
  broken 'an engine that .env names is told how to go back to itself' replace 's/^\(  if test "\$ok \$new" = "yes \$old"\); then next=/\1 \&\& test "$code" = 11; then next=/'
  broken 'one that does not run gets the words of one that runs' replace 's/^if runs; then cuts=yes;/if true; then cuts=yes;/'
  broken 'the hour is asked of one that does not run' replace 's/^else cuts=no; hour= /else cuts=no; hour="Not within an hour after a call to 000. " /'
  broken 'nobody looks after the question whether something of the service runs now' replace '/^next="Nothing was changed. Something of \$service runs now/d'
  broken 'a setting of the shell counts' replace 's/ "\${!RUSTERISK_@}"//'
  broken 'what the shell says about Compose counts' replace 's/ "\${!COMPOSE_@}"//'
  broken 'Docker is not told which compose file counts' replace 's/; export COMPOSE_FILE=compose\.yaml//'
  broken 'a second replace works beside the first' replace '/^lock  *#/d'
  broken 'replace keeps the lock while it waits for its yes' replace '/^flock -u 9/d'
  broken 'replace does not take the lock again after the yes' replace 's/^lock; next="Nothing was changed. .env names another/next="Nothing was changed. .env names another/'
  broken 'replace does not look again at .env after the yes' replace 's/; test "\$(sed -n "s\/^\$name=\/\/p" .env)" = "\$old"$//'
  broken 'a good end names the same command for the image that .env names' replace 's/; if test "\$new" = "\$old"; then look="docker compose logs \$service"; else look=\$back; fi /; look=$back /'
  broken 'an old one that does not work either is to be typed now' replace 's/ use "\$old" || { next="The old one does not work either[^}]*}; echo / use "$old" || false; echo /'
  broken 'an image of .env that does not start twice is to be typed now' replace 's/ use "\$old" || { next="It does not work, and it is the one that .env names[^}]*}; if test / use "$old" || false; if test /'
  broken 'nothing says what no engine means for a call to 000' replace 's/ alarm=; if test "\$service" = engine; then alarm=[^;]*; fi; unasked=/ alarm=; unasked=/'
  broken 'every service gets the sentence about 000' replace 's/ alarm=; if test "\$service" = engine; then \(alarm=[^;]*\); fi; unasked=/ \1; unasked=/'
  broken 'the run with the real docker fills a disk without a look at it' real/run.sh 's/^  small "\$c" && dd /  dd /'
  broken 'it fills a disk without an end' real/run.sh 's/ bs=4k count=16 / bs=4k /'
  broken 'nobody looks at that disk before the first file is written there' real/run.sh '/^  small "\$c" || {$/,/^  }$/d'
  broken 'a folder on the disk of its parent counts as a disk of its own' real/run.sh 's/ \[ "\$own" != "\$above" \] &&//'
  broken 'a large disk counts as a small one' real/run.sh 's/ && \[ "\$kb" -le 1024 \]$//'
  broken 'it asks only at its top where it is' real/run.sh '/^# The same once more/,/^fi$/d'
  broken 'the second time it says where it may run, and goes on' real/run.sh '/^# The same once more/,/^fi$/{/^  exit 2$/d;}'
  broken 'the second time it does not ask who runs it' real/run.sh '/^# The same once more/,/^fi$/s/\[ "\$(id -u)" != 0 \] || //'
  broken 'it makes a folder before it has asked the second time' real/run.sh 's/^export REAL_DOCKER$/mkdir -p "$told"/'
  broken 'a part of it does not ask where it is' real/run.sh '/^if \[ "\$part" = docker \]; then$/{n;N;N;N;N;d;}'
  broken 'a part of it says where it may run, and goes on' real/run.sh '/^  # And once more for this part alone/,/^  fi$/s/^    exit 2$/    :/'
  broken 'a part of it does not ask who runs it' real/run.sh 's/^\(  if \[ "\${GITHUB_ACTIONS:-}" != true \] || \[ "\${RUNNER_ENVIRONMENT:-}" != github-hosted \]\) || \[ "\$(id -u)" != 0 \]; then$/\1; then/'
  broken 'it makes an installation in whatever folder it stands in' real/run.sh '/^  \[ "\$PWD" = \/etc\/rusterisk \] || /d'
  broken 'it says where it makes an installation, and goes on' real/run.sh 's/^\(  \[ "\$PWD" = \/etc\/rusterisk \] || { echo [^;]*\); exit 2; }$/\1; }/'
  broken 'it makes a network before it has asked the second time' real/run.sh 's/^export REAL_DOCKER$/ip netns add rusterisk-outside/'
  broken 'it goes on when the name of its network is taken' real/run.sh 's/^\(    ip netns add rusterisk-outside\) || return 1$/\1/'
  broken 'it goes on when the name of its cable is taken' real/run.sh 's/^\(    ip link add rusterisk-out0 .*\) || return 1$/\1/'
  broken 'it takes away a cable that it has not made' real/run.sh 's/^    case \$outside_made in \*cable) \(.*\) ;; esac$/    \1/'
  broken 'it takes away a network that it has not made' real/run.sh 's/^    case \$outside_made in network\*) \(.*\) ;; esac$/    \1/'
  broken 'the names of its network are not its own' real/run.sh 's/rusterisk-out/out/g'
  broken 'nothing takes its network away after a stop' real/run.sh '/^  trap outside_away EXIT$/d'
  broken 'it asks about the way out without its network' real/run.sh 's/^  if \[ "\$outside_ready" = 0 \]; then$/  if true; then/'
  broken 'nothing takes its network away at the end of the look' real/run.sh '/^  outside_away$/d'
  broken 'nobody looks whether its network has gone' real/run.sh '/^  want .at the end of the look the network beside the machine is gone/{N;d;}'
  broken 'a machine whose ID cannot be read counts as one without' machine/machine-id 's/^if test -e "\$from"; then /if test -f "$from"; then /'
  broken 'whatever is read counts as an ID' machine/machine-id '/^\[\[ \$id =~ /d'
  broken 'the ID is written under its own name at once' machine/machine-id 's/> "\$to\/machine.new"; mv "\$to\/machine.new" "\$to\/machine" /> "$to\/machine" /'
  broken 'only root can read the ID' machine/machine-id 's/ umask 022;/ umask 077;/'
  broken 'echo writes the ID' machine/machine-id 's/; printf .%s\\n. "\$id" > /; echo "$id" > /'
  broken 'an ID that many machines have counts as the ID of one' machine/machine-id '/^if \[\[ \$id =~ \^\[0Ff-\]+\$ \]\]; then id=none; fi/d'
  broken 'the unit can write wherever root can' machine/rusterisk-machine.service '/^ProtectSystem=strict$/d'
  broken 'the unit has the network of the machine' machine/rusterisk-machine.service 's/^PrivateNetwork=yes$/PrivateNetwork=no/'
  broken 'the unit comes after Docker' machine/rusterisk-machine.service 's/^Before=/After=/'
  broken 'Docker does not start without the unit' machine/rusterisk-machine.service 's/^WantedBy=multi-user.target$/RequiredBy=docker.service/'
  broken 'everybody can enter the folder of the data' machine/rusterisk.conf 's/^\(d \/var\/lib\/rusterisk  *\)0700/\10755/'
  broken 'nothing makes the folder of the server' machine/rusterisk.conf '/^d \/var\/lib\/rusterisk\/server /d'
  broken 'the copies stay for ever' machine/rusterisk.conf 's/ 7d$/ -/'
  broken 'a key belongs to root' machine/rusterisk.conf 's/^\(f \/etc\/rusterisk\/smtp-password  *0400\) 10001 10001/\1 root  root /'
  broken 'the folder of the engine belongs to the server' machine/rusterisk.conf 's/^\(d \/var\/lib\/rusterisk\/engine  *0700\) 10002 10002/\1 10001 10001/'
  broken 'Docker ends all containers when it starts again itself' machine/daemon.json 's/true/false/'
  broken 'the engine does not get the buffer for sending that it asks for' machine/sysctl.conf 's/1048576$/524288/'
  broken 'the guide does not say that it is not for use yet' GUIDE.md 's/^\*\*NOT FOR USE YET\.\*\* //'
  broken 'the guide shows another mode for a folder' GUIDE.md 's/^    700 10001 10001 server$/    755 10001 10001 server/'
  broken 'the guide leaves a folder out of what it shows' GUIDE.md '/^    2750 10005 10004 tls\/phones$/d'
  broken 'the guide shows another setting than the file for sysctl has' GUIDE.md 's/^It says `net.core.wmem_max = 1048576`\.$/It says `net.core.wmem_max = 524288`./'
  broken 'the guide installs a file that is not there' GUIDE.md 's/deploy\/machine\/rusterisk\.conf \/etc/deploy\/machine\/tmpfiles.conf \/etc/'
  broken 'the guide names a line that .env does not have' GUIDE.md 's/`RUSTERISK_TIMEZONE`/`RUSTERISK_ZONE`/'
  broken 'the guide shows other lines of .env than it fills' GUIDE.md 's/^It shows 17 lines\./It shows 16 lines./'
  broken 'the guide starts a service together with what it needs' GUIDE.md 's/^    flock \/etc\/rusterisk docker compose up -d --no-deps engine$/    flock \/etc\/rusterisk docker compose up -d engine/'
  broken 'the guide starts a service without the lock of the scripts' GUIDE.md 's/^    flock \/etc\/rusterisk docker compose up -d --no-deps server$/    docker compose up -d --no-deps server/'
  broken 'the guide starts the server again without its 30 s' GUIDE.md 's/docker compose restart --no-deps -t 30 server/docker compose restart --no-deps server/'
  broken 'a link in the guide leads nowhere' GUIDE.md 's/(#10-data-that-comes-back)/(#10-data-that-came-back)/'
  broken 'the list in the last part of the guide leaves out what is planned' GUIDE.md '/^| A release job that publishes the images/d'
  broken 'a step of the guide that is planned is not marked' GUIDE.md 's/^\(- \*\*An image is a name with its digest\.\*\*\) \*\*Planned:\*\* you read/\1 You read/'
  broken 'the guide shows a sentence that no script says' GUIDE.md 's/`ON TRIAL, the pages are shut\.`/`ON TRIAL, the pages are closed.`/'
  # The compose file of an installation: each rule of the list, once.
  y=compose.yaml; engine='/^  engine:$/,/^  phones:$/'; phones='/^  phones:$/,/^  web:$/'; web='/^  web:$/,/^  server:$/'; server='/^  server:$/,/^networks:$/'
  broken 'the compose file does not say that it is not for use yet' $y '1d'
  broken 'a container can write to its own file system' $y 's/^    read_only: true$/    read_only: false/'
  broken 'a container keeps the capabilities that Docker gives' $y '/^    cap_drop: \[ALL\]$/d'
  broken 'a program in a container can gain privileges' $y '/^    security_opt: /d'
  broken 'a core dump is written' $y '/^      core: 0$/d'
  broken 'a service has more swap than memory' $y 's/^    memswap_limit: 128m$/    memswap_limit: 256m/'
  broken 'a service has no limit of memory' $y '/^    mem_limit: 512m$/d'
  broken 'a service that a person has stopped comes back by itself' $y 's/^    restart: unless-stopped$/    restart: always/'
  broken 'a service does not come back after Docker has started again' $y 's/^    restart: unless-stopped$/    restart: on-failure/'
  broken 'a log has no size' $y '/^        max-size: 10m$/d'
  broken 'a log goes to another place than a file' $y 's/^      driver: json-file$/      driver: journald/'
  broken 'Docker drops lines of the engine without a word' $y "${engine}s/^      options:\$/&${nl}        mode: non-blocking/"
  broken 'the engine runs as root' $y '/^    user: "10002:10002"$/d'
  broken 'both fronts run as one user' $y 's/^    user: "10004:10004"$/    user: "10003:10003"/'
  broken 'the server runs in the group of root' $y 's/^    user: "10001:10001"$/    user: "10001:0"/'
  broken 'the engine is on a bridge' $y 's/^    network_mode: host$/    networks: [server]/'
  broken 'a front is on the network of the host' $y 's/^    networks: \[web\]$/    network_mode: host/'
  broken 'a front has a name server' $y "${web}{/^    dns: /d;}"
  broken 'both fronts share a bridge' $y 's/^    networks: \[phones\]$/    networks: [web]/'
  broken 'the server is on the bridge of a front' $y 's/^    networks: \[server\]$/    networks: [server, web]/'
  broken 'the bridge of a front hides addresses behind the one of the machine' $y 's/enable_ip_masquerade: "false"/enable_ip_masquerade: "true"/'
  broken 'the bridge of a front is as Docker makes one by itself' $y '/^      com.docker.network.bridge.enable_ip_masquerade: /d'
  broken 'a front publishes a port' $y "${web}s/^    user: \"10003:10003\"\$/&${nl}    ports: [\"0.0.0.0:443:8443\"]/"
  broken 'the server has a port' $y "${server}s/^    user: \"10001:10001\"\$/&${nl}    ports: [\"127.0.0.1:8080:8080\"]/"
  broken 'a front may use every processor' $y "${web}{/^    cpus: 1\$/d;}"
  broken 'the server gets as much of the processors as the engine when all are busy' $y '/^    cpu_shares: 256$/d'
  broken 'the engine has a limit on its processors' $y "${engine}s/^    pids_limit: 64\$/&${nl}    cpus: 1/"
  broken 'a front may start any number of processes' $y "${phones}{/^    pids_limit: 64\$/d;}"
  broken 'the engine goes first when the machine runs out of memory' $y "${engine}s/^    oom_score_adj: -900\$/    oom_score_adj: 900/"
  broken 'the front for desk phones goes before the server' $y "${phones}s/^    oom_score_adj: -900\$/    oom_score_adj: 900/"
  broken 'the server stays longer than the front for pages' $y 's/^    oom_score_adj: 500$/    oom_score_adj: 0/'
  broken 'the front for desk phones has no more room for its log than the others' $y 's/^        max-file: "5"$/        max-file: "3"/'
  broken 'the server waits for its log' $y '/^        mode: non-blocking$/d'
  broken 'the front for pages does not get the name of the desk phones' $y "${web}{/^      RUSTERISK_PHONES_NAME: /d;}"
  broken 'the front for desk phones gets the name of the pages' $y "${phones}s/^      RUSTERISK_PHONES_NAME: .*/&${nl}      RUSTERISK_NAME: \${RUSTERISK_NAME:-}/"
  broken 'the engine does not get the name of the desk phones' $y "${engine}{/^      RUSTERISK_PHONES_NAME: /d;}"
  broken 'the server does not get the name of the desk phones' $y "${server}{/^      RUSTERISK_PHONES_NAME: /d;}"
  broken 'the engine does not get the address under which the internet reaches this machine' $y "${engine}{/^      RUSTERISK_EXTERNAL_ADDRESS: /d;}"
  broken 'the server does not get that address' $y "${server}{/^      RUSTERISK_EXTERNAL_ADDRESS: /d;}"
  broken 'that address has a value that .env does not give' $y 's/\${RUSTERISK_EXTERNAL_ADDRESS:-}/${RUSTERISK_EXTERNAL_ADDRESS:-192.0.2.1}/'
  broken 'the front for desk phones gets that address' $y "${phones}s/^      RUSTERISK_PHONES_NAME: .*/&${nl}      RUSTERISK_EXTERNAL_ADDRESS: \${RUSTERISK_EXTERNAL_ADDRESS:-}/"
  broken 'a missing name of the site stops every compose command' $y 's/\${RUSTERISK_NAME:-}/${RUSTERISK_NAME:?}/'
  broken 'a missing name of the site becomes localhost' $y 's/\${RUSTERISK_NAME:-}/${RUSTERISK_NAME:-localhost}/'
  broken 'a missing place of the machine counts as not set' $y 's/\${RUSTERISK_PLACE:?office or cloud}/${RUSTERISK_PLACE:-}/'
  broken 'the place of the machine is an office unless .env says otherwise' $y 's/\${RUSTERISK_PLACE:?office or cloud}/${RUSTERISK_PLACE:-office}/'
  broken 'a setting has a value that .env does not give' $y 's/\${RUSTERISK_START_EMPTY:-}/${RUSTERISK_START_EMPTY:-yes}/'
  broken 'the engine takes its site from a file' $y "${engine}s/^      RUSTERISK_LOG: .*/&${nl}      RUSTERISK_SITE_FILE: \/site.json/"
  broken 'the server takes connections without the front' $y "${server}s/^      RUSTERISK_LOG: .*/&${nl}      RUSTERISK_DEV_LISTEN: 0.0.0.0:8080/"
  broken 'a setting that is only for tests' $y "${engine}s/^      RUSTERISK_LOG: .*/&${nl}      RUSTERISK_TEST_SOUND_PORTS: 10000-10039/"
  broken 'an image comes from another line than the one that the scripts change' $y 's/^    image: \${WEB_IMAGE}$/    image: ${FRONT_IMAGE}/'
  broken 'an image is named in the compose file itself' $y 's/^    image: \${ENGINE_IMAGE}$/    image: registry.example\/engine:latest/'
  broken 'a front can write where its certificates are' $y "${web}{/^        target: \/tls\$/{n;d;};}"
  broken 'a front can write in the folder of the socket that it connects to' $y "${phones}{/^        target: \/run\/phones\$/{n;d;};}"
  broken 'the server can write in the folder of the socket of the engine' $y "${server}{/^        target: \/run\/engine\$/{n;d;};}"
  broken 'the server can write what a front says about its certificate' $y '/^        target: \/problem\/web$/{n;d;}'
  broken 'the server can write in the folder of a trial' $y '/^        target: \/trial$/{n;d;}'
  broken 'the server can write where the ID of the machine is' $y "${server}{/^        target: \/run\/rusterisk\$/{n;d;};}"
  broken 'the engine can write where the ID of the machine is' $y "${engine}{/^        target: \/run\/rusterisk\$/{n;d;};}"
  broken 'the server can write what the program for certificates says' $y '/^        target: \/certificates-state$/{n;d;}'
  broken 'Docker makes the folder of the data when it is missing' $y '/^        target: \/data$/,/create_host_path/s/create_host_path: false/create_host_path: true/'
  broken 'a mount does not say whether Docker makes its folder' $y '/^        target: \/trial$/,/create_host_path/{/^        bind:$/d;/create_host_path/d;}'
  broken 'the server does not start without the folder of the ID of the machine' $y "${server}s/^          create_host_path: true\$/          create_host_path: false/"
  broken 'the engine does not start without that folder' $y "${engine}s/^          create_host_path: true\$/          create_host_path: false/"
  broken 'the engine does not start without the folder of the messages' $y "${engine}{/^        target: \/voicemail\$/,/create_host_path/s/create_host_path: true/create_host_path: false/;}"
  broken 'the server can write where the messages are' $y "${server}{/^        target: \/voicemail\$/{n;d;};}"
  broken 'the engine does not learn how much room there is for messages' $y "${engine}{/^      RUSTERISK_VOICEMAIL_MB: /d;}"
  broken 'the engine does not get the ID of the machine' $y "${engine}s/^        source: \/run\/rusterisk\$/        source: \/run\/other/"
  broken 'the engine does not get the most minutes of a day' $y "${engine}{/^      RUSTERISK_MOST_MINUTES_A_DAY: /d;}"
  broken 'the server does not get the most minutes of a day' $y "${server}{/^      RUSTERISK_MOST_MINUTES_A_DAY: /d;}"
  broken 'a front has the socket of the other' $y "${phones}s/^        source: phones\$/        source: web/"
  broken 'a front has the socket that the server connects to' $y "${web}s/^        source: web\$/        source: run/"
  broken 'the front for desk phones has the socket for apps and pages' $y "${phones}s/^        source: phones\$/        source: apps/"
  broken 'the front for pages can write where the engine listens for apps and pages' $y "${web}{/^        source: apps\$/,/^          nocopy: true\$/{/^        read_only: true\$/d;};}"
  broken 'the data of the server lies in another folder than the scripts copy from' $y 's/^        source: \/var\/lib\/rusterisk\/server$/        source: \/var\/lib\/rusterisk\/data/'
  broken 'a container has the folder of the copies' $y 's/^        source: \/var\/lib\/rusterisk\/tls\/web$/        source: \/var\/lib\/rusterisk\/copies/'
  broken 'a container has the folder of the scripts' $y 's/^        source: \/var\/lib\/rusterisk\/certificates-state$/        source: \/etc\/rusterisk/'
  broken 'a container has the socket of Docker' $y 's/^        source: \/run\/rusterisk$/        source: \/var\/run\/docker.sock/'
  broken 'a volume takes over what the image has at that place' $y '/^          nocopy: true$/d'
  broken 'a socket lies on the disk' $y '/^  run:$/,/^  phones:$/{/^    driver_opts:$/d;/^      type: tmpfs$/d;/^      device: tmpfs$/d;/^      o: /d;}'
  broken 'a volume in memory has no limit' $y 's/o: size=64k,\(mode=755,nosuid,nodev,noexec,uid=10004\)/o: \1/'
  broken 'the volume of a socket belongs to another user than the one that makes the socket' $y 's/\(o: size=64k,mode=755,nosuid,nodev,noexec\),uid=10001,gid=10001/\1,uid=10003,gid=10003/'
  broken 'everybody can write in a volume' $y 's/mode=755,\(nosuid,nodev,noexec,uid=10002\)/mode=777,\1/'
  broken 'what lies in a volume can be started' $y 's/,nosuid,nodev,noexec//'
  broken 'a health check of its own' $y "${engine}s/^    user: \"10002:10002\"\$/&${nl}    healthcheck:${nl}      disable: true/"
  broken 'a time to end of its own' $y "${engine}s/^    user: \"10002:10002\"\$/&${nl}    stop_grace_period: 1m/"
  broken 'an order between services' $y "${web}s/^    user: \"10003:10003\"\$/&${nl}    depends_on: [server]/"
  broken 'another first process than the program' $y "${engine}s/^    user: \"10002:10002\"\$/&${nl}    init: true/"
  broken 'the engine is among the processes of the machine' $y "${engine}s/^    user: \"10002:10002\"\$/&${nl}    pid: host/"
  broken 'a service has every right on the machine' $y "${web}s/^    user: \"10003:10003\"\$/&${nl}    privileged: true/"
  broken 'a service gets a capability back' $y "${phones}s/^    cap_drop: \[ALL\]\$/&${nl}    cap_add: [NET_BIND_SERVICE]/"
  broken 'a bridge has a network that phones can be on' $y 's|- subnet: 198.18.0.16/28|- subnet: 192.168.0.16/28|'
  broken 'two bridges share a network' $y 's|- subnet: 198.18.0.16/28|- subnet: 198.18.0.0/28|'
  broken 'a bridge takes the network that Docker gives it' $y '/^    ipam:$/,/^        - subnet: /d'
  broken 'a service that the list does not name' $y "s/^networks:\$/  other:${nl}    image: registry.example\/other${nl}${nl}&/"
  broken 'a part of the file comes from another file' $y "s/^name: rusterisk\$/&${nl}include: [more.yaml]/"
  broken 'the project has another name' $y 's/^name: rusterisk$/name: pbx/'
  broken 'a part of the file is taken from another place in it' $y "${engine}s/^    cap_drop: \[ALL\]\$/    cap_drop: \&drop [ALL]/;${web}s/^    cap_drop: \[ALL\]\$/    cap_drop: *drop/"
  broken 'a key is the folder of the scripts' $y 's/^    file: \/etc\/rusterisk\/apns-key.p8$/    file: \/etc\/rusterisk/'
  broken 'the server has a key that the list does not have' $y 's/^    secrets: \[apns-key, /    secrets: [other-key, apns-key, /'
  broken 'the server gets no key until a person changes the file' $y 's/^    secrets: \[apns-key, /    # secrets: [apns-key, /'
  y=compose.jq
  broken 'a key that the list does not name passes' $y 's/select(\$ought | has(\$key) | not)$/select(false)/'
  broken 'a value that differs passes' $y 's/select(\$is\[\$key\] != \.value)$/select(false)/'
  broken 'a key that is missing passes' $y 's/select(\$is | has(\$key) | not) | select(may_be_left_out | not)$/select(false)/'
  broken 'the file may leave out what only Compose may leave out' $y 's/^def may_be_left_out: \$by == "compose" and /def may_be_left_out: /'
  broken 'what Compose leaves out counts as missing' $y 's/^def may_be_left_out: .*/def may_be_left_out: false;/'
  broken 'what Compose prints in bytes is not taken for the same' $y 's/^  (if has("mem_limit") then \.mem_limit |= bytes else \. end)$/  ./'
  broken 'the two limits that Compose prints are not taken for the one that is written' $y 's/^def one_limit: .*/def one_limit: .;/'
  broken 'the name that Compose gives a volume counts as a key of its own' $y 's/ then del(\.name) else \. end));$/ then . else . end));/'
  broken 'what Compose prints for nothing counts as a key' $y 's/^def without_nothing: .*/def without_nothing: .;/'
  broken 'the lines of .env are not filled in for what Compose prints' $y 's/ | (if \$by == "compose" then filled else \. end) | flat) as \$ought$/ | flat) as $ought/'
  broken 'the place that Compose prints for a key counts as a key of its own' $y 's/^  | (if (\.secrets | type) == "array" then \.secrets |= map(as_a_name) else \. end);$/  ;/'
  broken 'the list names no network for a bridge' $y 's/^def bridge(\$net): .*/def bridge($net): {driver: "bridge"};/'
  broken 'what stands below the name of a network at a service passes' $y 's/ and all(\.networks\[\]; \. == null or \. == {})//'
  broken 'the list does not say that nothing of a container can be written' $y '/^  read_only: true,$/d'
  broken 'the list gives a front twice the memory' $y 's/^def front(\$name; \$user; \$files): every + memory(128)/def front($name; $user; $files): every + memory(256)/'
  y=example.env
  broken 'example.env lacks a line that the compose file reads' $y '/^RUSTERISK_SMTP_CA_FILE=$/d'
  broken 'example.env has a line that nothing reads' $y "s/^RUSTERISK_LOG=\$/&${nl}RUSTERISK_EXTRA=/"
  broken 'example.env gives a setting a value' $y 's/^RUSTERISK_PLACE=$/RUSTERISK_PLACE=office/'
  broken 'example.env does not name the compose file' $y '/^COMPOSE_FILE=/d'
  broken 'example.env lets Compose read a second file' $y 's/^COMPOSE_FILE=compose.yaml$/COMPOSE_FILE=compose.yaml:compose.override.yaml/'
  echo "$n breaks, bash $BASH_VERSION"; exit $bad
fi

mkdir "$top/bin"; export PATH="$top/bin:$PATH" TRY=$$ TRY_BASH=$BASH
h() { printf '%064d' "$1"; }
O=r/s@sha256:$(h 1); N=r/n@sha256:$(h 2); E=r/e@sha256:$(h 3); F=r/f@sha256:$(h 4); L=r/l@sha256:$(h 5); H=r/h@sha256:$(h 6); I=r/i@sha256:$(h 7)
P=r/p@sha256:$(h 8); Q=r/q@sha256:$(h 9); C=r/c@sha256:$(h 10); D=r/d@sha256:$(h 11)
cat > "$top/bin/docker" <<'END'
#!/bin/bash
for v in "${!RUSTERISK_@}" "${!COMPOSE_@}"; do [ "$v=${!v}" = COMPOSE_FILE=compose.yaml ] || echo "$v=${!v}" >> "$W/shell"; done   # what Compose would take from the shell, where it beats .env
[ "${COMPOSE_FILE:-}" = compose.yaml ] || echo 'no COMPOSE_FILE' >> "$W/shell"                                                     # and whether it is told which compose file counts
if [ "$*" = 'compose config --quiet' ] && [ -z "${BAD_FILE:-}" ]; then exit 0; fi   # it only reads, and what it reads is right
echo "docker $*" >> "$W/log"; d=$W/top/server; db=$d/rusterisk.db; j=$db-journal
if [ -n "${BAD_FILE:-}" ] && [[ "$*" == compose* ]]; then echo 'required variable RUSTERISK_PLACE is missing a value' >&2; exit 1; fi   # with such a file no compose command works
if [ -n "${FAIL:-}" ] && [[ "$*" == *$FAIL* ]]; then exit 1; fi
if [ -n "${MEANWHILE_AT:-}" ] && [[ "$*" == *$MEANWHILE_AT* ]] && [ ! -e "$W/did" ]; then meanwhile; fi   # while this command runs, somebody types in a second window
named() { local v; v=$(printenv "$1") || v=$(sed -n "s/^$1=//p" "$W/etc/.env"); echo "$v"; }
# SQLite would roll a journal that belongs to another database into this one.
roll() { if [ -s "$j" ] && [ "$(cat "$j")" != "of $(tail -1 "$db")" ]; then echo DAMAGED >> "$db"; fi; : > "$j"; }
case "$*" in
  "image inspect"*) grep -qxF "$3" "$W/local" ;;
  "pull "*) [ -z "${AWAY:-}" ] && echo "$2" >> "$W/local" ;;
  "compose stop"*server) if [ -n "${SLOW:-}" ]; then echo stopping > "$W/running"; kill -TERM "$PPID"; exit 130; fi   # stopped by hand while Docker stops it
    echo no > "$W/running" ;;
  "compose start server") [ -s "$W/image" ] || exit 0; [ "$(cat "$W/running")" != stopping ] || exit 0   # no container, or one that Docker is still stopping, which counts as running
    roll; echo yes > "$W/running" ;;
  "compose restart --no-deps -t 30 server") [ -s "$W/image" ] || exit 0; roll; echo yes > "$W/running" ;;   # it waits for the end first
  "compose rm -sf server") echo no > "$W/running"; : > "$W/image" ;;
  *"check-database before.new") [ -z "${SPOILS:-}" ] || echo SPOILED >> "$db"
    if [[ $(named SERVER_IMAGE) == r/s* ]] && grep -q changed "$d/before.new"; then exit 1; fi
    [ -s "$d/before.new" ] && ! grep -q BAD "$d/before.new" && echo spoiled >> "$d/before.new" ;;
  *"rusterisk-server calls") cat > /dev/null; echo x >> "$W/asked"   # like the real one, it reads what is typed
    if [ -n "${RISES:-}" ] && [ "$(wc -l < "$W/asked")" -ge 2 ]; then echo yes > "$W/$RISES.up"; fi   # that service has come up by itself while the question waited
    if [ "$(wc -l < "$W/asked")" -ge "${FROM_ASK:-1}" ]; then exit "${CALLS:-0}"; else exit "${AT_FIRST:-0}"; fi ;;
  "compose up"*server) [ -e "$db" ] || exit 1
    image=$(named SERVER_IMAGE); was=$(cat "$W/image"); runs=$(cat "$W/running")
    if [ "$runs" != no ] && [ "$image" = "$was" ]; then exit 0; fi
    if [ "$runs" = yes ] && [[ $was == r/n* ]]; then echo TWO >> "$db"; fi   # the database was changed below a server that ran
    [ -e "$W/top/trial/trial" ] || echo opened >> "$W/opened"
    roll; echo yes > "$W/running"; echo "$image" > "$W/image"
    if [[ $image == r/n* ]]; then echo changed >> "$db"; echo 'of changed' > "$j"; fi ;;
  "compose up"*engine|"compose up"*phones|"compose up"*web|"compose up"*certificates) s=${*: -1}; image=$(named "$(echo "$s" | tr '[:lower:]' '[:upper:]')_IMAGE"); was=$(cat "$W/$s")
    if [ -n "${FIXED:-}" ]; then image=$was; fi                                                 # a compose file that does not take the image from .env
    if [[ " $* " != *" --force-recreate "* ]] && [ "$image" = "$was" ] && [ "$(cat "$W/$s.up")" != no ]; then exit 0; fi
    if [ -n "${NOT_MADE:-}" ] && [ "$image" != "$was" ]; then exit 1; fi                       # the new container cannot be made, and the old one goes on
    if [ -n "${SLOW:-}" ]; then echo stopping > "$W/$s.up"; kill -TERM "$PPID"; exit 130; fi     # stopped by hand while Docker stops the old one
    echo "$image" > "$W/$s"; echo yes > "$W/$s.up"; echo "$image" >> "$W/$s.starts"
    if [ -n "${DIES:-}" ] && [[ $image == r/[fi]* ]]; then echo dies > "$W/$s.up"; fi            # healthy at first, it ends soon after, and Docker starts it again
    [ -n "${QUIET:-}" ] || ! { [[ $image == r/[dfiq]* ]] && [ -n "${SICK:-}" ]; } ;;
  "compose ps --status running --quiet "*) [ "$(cat "$W/$6.up")" = no ] || echo id ;;
  "compose ps --quiet server") [ "$(cat "$W/running")" = no ] || echo server ;;
  "compose ps --quiet "*) [ "$(cat "$W/$4.up")" = no ] || echo "$4" ;;
  "inspect --format "*) [ -n "${4:-}" ] || exit 1; [ -z "${MUTE_LATER:-}" ] || [ ! -s "$W/slept" ] || exit 1   # asked after the 12 s, Docker does not answer
    if [ "$4" = server ]; then up=$(cat "$W/running"); image=$(cat "$W/image"); n=0; else up=$(cat "$W/$4.up"); image=$(cat "$W/$4"); n=$(wc -l < "$W/$4.starts" | tr -d ' '); fi
    status=running; if [ "$up" = no ]; then status=exited; fi
    health=healthy; if { [[ $image == r/[dfiq]* ]] || [ -n "${ALL_SICK:-}" ]; } && [ -n "${SICK:-}" ]; then health=starting; fi
    if [ "$4" = server ] && [[ $image == ${HANGS:-none}* ]]; then health=starting; fi
    if [ "$4" = certificates ] || [ "$4" = "${BARE:-none}" ]; then health=none; fi
    f=$3; f=${f//'{{if .State.Health}}{{.State.Health.Status}}{{else}}none{{end}}'/$health}; f=${f//'{{.State.Health.Status}}'/$health}
    f=${f//'{{.State.Status}}'/$status}; f=${f//'{{.Config.Image}}'/$image}; echo "${f//'{{.State.StartedAt}}'/T$n}" ;;   # what was asked for, in its order
esac
END
cat > "$top/bin/flock" <<'END'
#!/bin/bash
# The lock of the folder, as the scripts ask for it: a file with the number of the script that has it. It is free once that script has ended.
case $1 in
  -n) owner=$(cat "$W/lock" 2> /dev/null); if [ -n "$owner" ] && [ "$owner" != "$PPID" ] && kill -0 "$owner" 2> /dev/null; then exit 1; fi; echo "$PPID" > "$W/lock" ;;
  -u) rm -f "$W/lock"; if [ "${MEANWHILE_AT:-}" = question ] && [ ! -e "$W/did" ]; then meanwhile; fi ;;   # while the question waits, somebody types in a second window
esac
END
cat > "$top/bin/meanwhile" <<'END'
#!/bin/bash
# What somebody types in a second window: another of the scripts, which says yes if it is asked. "busy" is one that is still at work there when this one goes on.
: > "$W/did"
if [ "$MEANWHILE" = busy ]; then echo "$TRY" > "$W/lock"; exit 0; fi
read -r script arguments <<< "$MEANWHILE"
MEANWHILE_AT='' "$TRY_BASH" "$W/$script" $arguments <<< yes > "$W/out2" 2>&1; echo $? > "$W/code2"
END
cat > "$top/bin/sync" <<'END'
#!/bin/bash
echo x >> "$W/syncs"
if [ "$(wc -l < "$W/syncs" | tr -d ' ')" = "${STOP_AT:-no}" ]; then kill -TERM "$PPID"; fi
END
cat > "$top/bin/ln" <<'END'
#!/bin/bash
test -z "${TWO_DISKS:-}" || exit 1
exec /bin/ln "$@"
END
cat > "$top/bin/cp" <<'END'
#!/bin/bash
echo x >> "$W/cps"; if [ "$(wc -l < "$W/cps" | tr -d ' ')" = "${FULL_AT:-no}" ]; then echo half > "${@: -1}"; exit 1; fi
exec /bin/cp "$@"
END
cat > "$top/bin/sleep" <<'END'
#!/bin/bash
# Time passes. What Docker was still stopping has ended, and what has ended by itself runs again.
echo "$1" >> "$W/slept"
for f in "$W/running" "$W"/*.up; do
  case $(cat "$f") in stopping) echo no > "$f" ;; dies) echo yes > "$f"; echo again >> "${f%.up}.starts" ;; esac; done
END
chmod +x "$top/bin/cp" "$top/bin/sleep"
chmod +x "$top/bin/docker" "$top/bin/sync" "$top/bin/ln" "$top/bin/flock" "$top/bin/meanwhile"
again() { unset FAIL STOP_AT CALLS; }
fresh() {   # an old server that runs, and what an update of last month left behind
  local s; W=$(mktemp -d "$top/w.XXXXXX") || exit 1; export W; mkdir -p "$W/etc" "$W/top/server" "$W/top/copies" "$W/top/trial"
  again; unset FULL_AT SPOILS SICK AWAY FROM_ASK AT_FIRST TWO_DISKS ENGINE_IMAGE SERVER_IMAGE SLOW NOT_MADE DIES MUTE_LATER FIXED RISES QUIET HANGS BARE ALL_SICK MEANWHILE MEANWHILE_AT BAD_FILE; d=$W/top/server; c=$W/top/copies; t=$W/top/trial/trial
  printf 'RUSTERISK_NAME=x\nSERVER_IMAGE=%s\nENGINE_IMAGE=%s\nPHONES_IMAGE=%s\nWEB_IMAGE=%s\nCERTIFICATES_IMAGE=%s\n' "$O" "$E" "$H" "$P" "$C" > "$W/etc/.env"
  echo old-data > "$d/rusterisk.db"; : > "$d/rusterisk.db-journal"; echo id > "$d/machine"
  echo last-month > "$c/before.db"; echo older > "$c/after.db"; echo "SERVER_IMAGE=$L" > "$c/image"; touch "$c/trial"
  echo yes > "$W/running"; echo "$O" > "$W/image"; echo "$E" > "$W/engine"; printf '%s\n' "$O" "$E" "$H" "$P" "$C" > "$W/local"; : > "$W/log"
  echo "$H" > "$W/phones"; echo "$P" > "$W/web"; echo "$C" > "$W/certificates"; for s in engine phones web certificates; do echo yes > "$W/$s.up"; : > "$W/$s.starts"; done; : > "$W/slept"
  for s in update-server back-server replace; do sed -e "s|/etc/rusterisk|$W/etc|g" -e "s|/var/lib/rusterisk|$W/top|g" "$from/$s" > "$W/$s"; done
}
state() { echo "$(cat "$W/running") $(cut -c1-3 "$W/image") $(sed -n 's/^SERVER_IMAGE=//p' "$W/etc/.env" | cut -c1-3) [$(tr '\n' ' ' < "$d/rusterisk.db")] $(test -e "$t" && echo trial)$(test -e "$d/machine" || echo waits)"; }
want() {
  if [ "$2" = "$3" ]; then ok=$((ok+1)); return; fi
  echo "WRONG  $1: $2, not $3"; bad=1; if [ -n "${QUICK:-}" ]; then exit 1; fi
}
has() { if grep -qF -- "$3" "$2"; then want "$1" yes yes; else want "$1" "$(tail -1 "$2")" "something with: $3"; fi; }
OLD='yes r/s r/s [old-data ] '; NEW='yes r/n r/n [old-data changed ] '
update() { "$BASH" "$W/update-server" "$N" > "$W/out" 2>&1; }
back() { "$BASH" "$W/back-server" "$@" <<< "${SAY:-yes}" > "$W/out" 2>&1; }
swap() { local a=$1; shift; "$BASH" "$W/replace" "$@" <<< "$a" > "$W/out" 2>&1; }
second() { cat "$W/code2" 2> /dev/null || echo none; }                                  # how the script in the second window ended
late() {   # SCRIPT ARGUMENTS: the script with a question that waits 1 s and not 5 minutes, and a yes that comes after 5 s
  sed -e 's/read -t 300 /read -t 1 /' -e 's/ -lt 300 / -lt 1 /' "$W/$1" > "$W/brief"; shift
  "$BASH" "$W/brief" "$@" < <(/bin/sleep 5; echo yes) > "$W/out" 2>&1
}
shown() {   # SCRIPT ARGUMENTS: the script with a question that waits 1 s, at a terminal of its own where nobody types. out is what stands on that screen. This needs ruby
  sed -e 's/read -t 300 /read -t 1 /' -e 's/ -lt 300 / -lt 1 /' "$W/$1" > "$W/brief"; shift
  ruby -rpty -rtimeout -e 'r, _w, pid = PTY.spawn(*ARGV); begin; Timeout.timeout(60) { loop { print r.readpartial(4096) } }; rescue EOFError, Errno::EIO; rescue Timeout::Error; Process.kill("KILL", pid); puts "It has not ended."; end' "$BASH" "$W/brief" "$@" 2>&1 | tr -d '\r' > "$W/out"
}
wait_for='Nothing was changed. Another ./update-server, ./back-server or ./replace runs on this machine, or a docker command that one of them has started. Wait for it. If it hangs, stop it in its own window with Ctrl-C and type what it says. If that window is gone, its docker command is over within 3 minutes as a rule: then type this again.'
engine() { echo "$(cut -c1-3 "$W/engine") $(sed -n 's/^ENGINE_IMAGE=//p' "$W/etc/.env" | cut -c1-3)"; }
asks() { wc -l < "$W/asked" | tr -d ' '; }                                              # how often calls was asked
phones() { echo "$(cut -c1-3 "$W/phones") $(sed -n 's/^PHONES_IMAGE=//p' "$W/etc/.env" | cut -c1-3)"; }
of() { echo "$(cut -c1-3 "$W/$1") $(sed -n "s/^$(echo "$1" | tr '[:lower:]' '[:upper:]')_IMAGE=//p" "$W/etc/.env" | cut -c1-3)"; }
later() { sleep later; }                                                                # what Docker was still stopping has ended
by_file() { if [ -e "$t" ]; then back; else docker compose restart --no-deps -t 30 server; fi; }   # after a power cut, by the guide
by_word() {   # does what the last line says
  case "$(tail -1 "$W/out")" in
    *': docker compose restart '*|*': docker compose start '*) eval "$(tail -1 "$W/out" | sed 's/.*: \(docker compose [a-z]*start.* server\)   .*/\1/')" ;;   # as it is printed
    *'same command again: ./back-server restore'*) back restore ;; *'./back-server'*) back ;;
    *'Nothing was changed.'*) ;; *) echo nothing-named >> "$d/rusterisk.db" ;; esac
}
part() { head -"$1" "$W/$2" > "$W/cut"; "$BASH" -n "$W/cut" 2> /dev/null || echo 'fi' >> "$W/cut"; "$BASH" "$W/cut" ${3:+"$3"} ${4:+"$4"} <<< yes > /dev/null 2>&1; }
lines() { wc -l < "$from/$1" | tr -d ' '; }
only() { case " $* " in *" ${ONLY:-$1} "*) ;; *) false ;; esac; }                         # which breaks these checks are for

for s in update-server back-server replace; do
  want "$s saves .env before each rename" "$(grep -c 'mv .env.new .env' "$from/$s") $(grep -c '> .env.new; sync; mv .env.new .env; sync' "$from/$s")" '1 1'
  want "$s lets no call of docker exec take what is typed" "$(grep -c 'exec -T server rusterisk-server calls' "$from/$s") $(grep -c 'exec -T server rusterisk-server calls < /dev/null' "$from/$s")" '1 1'
  want "$s says in its second line that it is not for use yet" "$(sed -n 2p "$from/$s" | cut -c1-17)" '# NOT FOR USE YET'
  want "$s does not go by the language of the machine" "$(grep -c '^set .* export LC_ALL=C;' "$from/$s")" 1
  want "$s keeps what it writes from everybody else" "$(grep -c '^set -Eeuo pipefail; umask 077;' "$from/$s")" 1
  want "$s touches no second service" "$(grep -cE 'docker compose (up|run|restart) ' "$from/$s")" "$(grep -cE 'docker compose (up|run|restart) .*--no-deps ' "$from/$s")"
  want "$s waits for health, and not for ever" "$(grep -c 'docker compose up ' "$from/$s")" "$(grep -cE 'docker compose up .*--wait .*--wait-timeout (180|60) ' "$from/$s")"
  want "$s asks Docker whether compose.yaml and .env are right, before it asks or stops anything" "$(grep -A1 "^trap 'echo \"STOPPED by hand" "$from/$s" | grep -c '^usage=$next; next=.Nothing was changed\. compose\.yaml or \.env is not right, and the lines above say where\..; docker compose config --quiet; next=$usage ')" 1
  want "$s asks Docker itself what it has started" "$(grep -c 'docker compose up ' "$from/$s")" "$(grep -A1 'docker compose up ' "$from/$s" | grep -cE '^healthy server \|\| false$|&& was=\$\(is\) && good && stays; \}$')"; done
# The run with the real docker fills a disk in one step. These stand-ins say on which disk a folder lies, and how much that disk holds.
mkdir "$top/disk"; printf '%s\n' '#!/bin/bash' '[ -z "${NO_STAT:-}" ] || exit 1' 'case $3 in */..) echo "$ABOVE" ;; *) echo "$OWN" ;; esac' > "$top/disk/stat"
printf '%s\n' '#!/bin/bash' '[ "$KB" != none ] || exit 1' 'printf "1K-blocks\n%8s\n" "$KB"' > "$top/disk/df"; chmod +x "$top/disk/stat" "$top/disk/df"
eval "$(sed -n '/^small() {$/,/^}$/p' "$from/real/run.sh" | head -n 6)"                    # that function and no line more
disk() { ( export OWN=$1 ABOVE=$2 KB=$3 NO_STAT=${4:-} PATH="$top/disk:$PATH"; if small "$top"; then echo small; else echo no; fi ); }
want 'the run with the real docker takes a folder for a small disk of its own when it lies on another disk than its parent and holds 1 MiB at most' "$(disk 7 1 64) $(disk 7 1 1024)" 'small small'
want 'and not when it lies on the disk of its parent, when that disk is larger, or when nobody can say' "$(disk 1 1 64) $(disk 7 1 1025) $(disk 7 1 480000000) $(disk 7 1 64 yes) $(disk 7 1 none)" 'no no no no no'
want 'it fills a disk only after that look, with no more than a small disk holds, and writes nothing there before' "$(grep -c 'dd if=' "$from/real/run.sh") $(grep -c '^  small "\$c" && dd if=/dev/zero of="\$c/filler" bs=4k count=16 > /dev/null 2>&1$' "$from/real/run.sh") $(grep -A1 '^  mount -t tmpfs -o size=64k,mode=0700 tmpfs "\$c"$' "$from/real/run.sh" | grep -c '^  small "\$c" || {$')" '1 1 1'
# It changes the machine, so it asks where it is: at its top, once more right before its first command that changes the machine, and in each part.
# Of that file, these few lines run here, and only when they are one whole "if". Besides them only the function above and the two below do. Nothing else of it runs anywhere but on GitHub.
printf '%s\n' '#!/bin/bash' 'echo "$ID_U"' > "$top/disk/id"; chmod +x "$top/disk/id"
lines_of() { sed -n "$1,$(($1+$2-1))p" "$from/real/run.sh"; }                                  # LINE LINES: these lines of it
where() {   # LINE LINES GITHUB_ACTIONS RUNNER_ENVIRONMENT ID: what these lines do on such a machine
  local text; text=$(lines_of "$1" "$2")
  case $text in 'if ['*$'\n''fi'|'  if ['*$'\n''  fi') ;; *) echo 'not one if '; return ;; esac
  ( export GITHUB_ACTIONS=$3 RUNNER_ENVIRONMENT=$4 ID_U=$5 PATH="$top/disk:$PATH"; eval "$text"; echo goes-on ) 2>&1 | tr '\n' ' '
}
ask_top='^if \[ "\${GITHUB_ACTIONS:-}" != true \] || \[ "\${RUNNER_ENVIRONMENT:-}" != github-hosted \] ||$'
ask_part='^  if \[ "\${GITHUB_ACTIONS:-}" != true \] || \[ "\${RUNNER_ENVIRONMENT:-}" != github-hosted \] || \[ "\$(id -u)" != 0 \]; then$'
g1=$(grep -n "$ask_top" "$from/real/run.sh" | sed -n 1p | cut -d : -f 1); g2=$(grep -n "$ask_top" "$from/real/run.sh" | sed -n 2p | cut -d : -f 1); g1=${g1:-1}; g2=${g2:-1}
no='Only as root on a runner that GitHub hosts, where nothing of an installation is. '
want 'the run with the real docker asks where it is at its top, and with the same lines once more' "$(grep -c "$ask_top" "$from/real/run.sh") $(lines_of "$g2" 5)" "2 $(lines_of "$g1" 5)"
want 'nothing before that second time changes the machine, and the first command that does comes right after it' "$(sed -n "1,${g2}p" "$from/real/run.sh" | grep -cE '^((twice|docker|install|mount|umount|rm|dd|systemctl|curl|chown|chmod|mkdir|touch|cp|mv|ln|tee|cd|ip|fresh|start) |[A-Za-z]+=\$\((mktemp|image) )') $(lines_of $((g2+6)) 1)" '0 W=$(mktemp -d) || exit 1'
want 'the second time it goes on only as root on a runner that GitHub hosts' "$(where "$g2" 5 '' github-hosted 0)$(where "$g2" 5 true self-hosted 0)$(where "$g2" 5 true github-hosted 501)" "$no$no$no"
want 'each part of it asks once more, as its first step' "$(grep -c "$ask_part" "$from/real/run.sh") $(grep -A2 '^if \[ "\$part" = [a-z-]* \]; then$' "$from/real/run.sh" | grep -c "$ask_part")" '5 5'
no='Only as root on a runner that GitHub hosts. '; said=; while read -r g; do said="$said$(where "$g" 4 true github-hosted 0)$(where "$g" 4 '' github-hosted 0)$(where "$g" 4 true self-hosted 0)$(where "$g" 4 true github-hosted 501)"; done < <(grep -n "$ask_part" "$from/real/run.sh" | cut -d : -f 1)
want 'and a part goes on only as root on a runner that GitHub hosts' "$said" "goes-on $no$no${no}goes-on $no$no${no}goes-on $no$no${no}goes-on $no$no${no}goes-on $no$no$no"
want 'it makes its installation only where it stands in /etc/rusterisk, and asks that before anything else' "$(grep -A1 '^fresh() {' "$from/real/run.sh" | grep -c '^  \[ "\$PWD" = /etc/rusterisk \] || { echo .This makes an installation, and only where it stands in /etc/rusterisk\..; exit 2; }$')" 1
# It puts a network beside the machine for one look. The two functions that make it and take it away run here, and no line more, with a stand-in for ip that writes down what it is asked.
mkdir "$top/net"; printf '%s\n' '#!/bin/bash' 'echo "ip $*" >> "$NET"; case "$*" in "$TAKEN"*) exit 1 ;; esac' > "$top/net/ip"; chmod +x "$top/net/ip"
beside() {   # TAKEN: what they ask of ip when the command that begins so fails, as it does for a name that is there already
  local text; text=$(sed -n -e '/^  outside_make() {$/,/^  }$/p' -e '/^  outside_away() {$/,/^  }$/p' "$from/real/run.sh")
  [ "$(grep -c '^  outside_[a-z]*() {$' <<< "$text")" = 2 ] || { echo 'not the two functions'; return; }
  : > "$top/net/log"
  # shellcheck disable=SC2034
  ( export NET=$top/net/log TAKEN=$1 PATH="$top/net:$PATH"; outside_made=; listener=; eval "$text"; outside_make; echo "ends with $?" >> "$NET"; outside_away ) > /dev/null 2>&1
  tr '\n' '|' < "$top/net/log"
}
net='ip netns add rusterisk-outside|'; cable='ip link add rusterisk-out0 type veth peer name rusterisk-out1 netns rusterisk-outside|'
want 'when the name of its network is taken, it makes nothing more and takes nothing away' "$(beside 'netns add')" "${net}ends with 1|"
want 'when the name of its cable is taken, it takes away the network that it has made, and no cable' "$(beside 'link add')" "$net${cable}ends with 1|ip netns del rusterisk-outside|"
want 'when it has made both, it gives each end its address and takes both away' "$(beside none)" "$net${cable}ip addr add 192.0.2.1/30 dev rusterisk-out0|ip link set rusterisk-out0 up|ip -n rusterisk-outside addr add 192.0.2.2/30 dev rusterisk-out1|ip -n rusterisk-outside link set rusterisk-out1 up|ends with 0|ip link del rusterisk-out0|ip netns del rusterisk-outside|"
want 'it takes them away after a stop as well, and asks about the way out only when all of it is made' "$(grep -A3 '^  trap outside_away EXIT$' "$from/real/run.sh" | tr '\n' '|') $(grep -c '^  if \[ "\$outside_ready" = 0 \]; then$' "$from/real/run.sh")" "  trap outside_away EXIT|  trap 'exit 1' INT TERM HUP|  outside_make|  outside_ready=\$?| 1"
want 'at the end of the look it takes them away, and looks whether the real ip has done so' "$(grep -c '^  outside_away$' "$from/real/run.sh") $(grep -A1 '^  outside_away$' "$from/real/run.sh" | grep -c "^  want 'at the end of the look the network beside the machine is gone, and its cable' ")" '1 1'
# The files of the machine. The small script of the unit runs here, on a file and a folder of its own.
mid() {   # WHAT: what it does when the place of the ID is that: missing, folder (there, and cannot be read), empty, or what is in it. An older file is there before
  local w=$top/mid end; rm -rf "$w"; mkdir -p "$w/run"; echo before > "$w/run/machine"
  case $1 in missing) ;; folder) mkdir "$w/id" ;; empty) : > "$w/id" ;; *) printf '%s\n' "$1" > "$w/id" ;; esac
  sed -e "s|/sys/class/dmi/id/product_uuid|$w/id|" -e "s|/run/rusterisk|$w/run|" "$from/machine/machine-id" > "$w/script"
  ( umask 077; "$BASH" "$w/script" > /dev/null 2>&1 ); end=$?
  echo "$end [$(cat "$w/run/machine")] [$(ls "$w/run" | tr '\n' ' ')]"
}
m=$from/machine; conf() { grep -v '^#' "$m/rusterisk.conf" | tr -s ' '; }
want 'the unit writes the ID of the machine where the server reads it, under another name first, and for everybody to read' "$(mid 4C4C4544-0042-3510) $(ls -l "$top/mid/run/machine" | cut -c1-10) $(grep -c "; printf '%s\\\\n' \"\\\$id\" > \"\\\$to/machine.new\"; mv \"\\\$to/machine.new\" \"\\\$to/machine\" " "$m/machine-id")" '0 [4C4C4544-0042-3510] [machine ] -rw-r--r-- 1'
want 'an ID that echo would take for an option is written as it is' "$(mid -n) $(mid -e)" '0 [-n] [machine ] 0 [-e] [machine ]'
want 'an ID of nothing but 0, F and hyphens is the ID of no machine, and any other one stays' "$(mid FFFFFFFF-FFFF-FFFF-FFFF-FFFFFFFFFFFF) $(mid 00000000-0000-0000-0000-000000000000) $(mid ffff-0000) $(mid F0F0-0001)" '0 [none] [machine ] 0 [none] [machine ] 0 [none] [machine ] 0 [F0F0-0001] [machine ]'
want 'it writes none only on a machine that has no such ID' "$(mid missing)" '0 [none] [machine ]'
want 'an ID that is there and cannot be read, or that is none, changes nothing' "$(mid folder) $(mid empty) $(mid "$(printf '%0129d' 1)")" '1 [before] [machine ] 1 [before] [machine ] 1 [before] [machine ]'
want 'the unit can write only below /run, and has no network and no way to more rights' "$(grep -cxE 'NoNewPrivileges=yes|PrivateNetwork=yes|ProtectSystem=strict|ReadWritePaths=/run' "$m/rusterisk-machine.service") $(grep -cE '^(ReadWritePaths|BindPaths|ProtectSystem|PrivateNetwork|NoNewPrivileges)=' "$m/rusterisk-machine.service")" '4 4'
want 'systemd runs it before Docker, and Docker starts without it' "$(grep -c '^Before=docker.service$' "$m/rusterisk-machine.service") $(grep -c '^Type=oneshot$' "$m/rusterisk-machine.service") $(grep -c '^ExecStart=/etc/rusterisk/machine-id$' "$m/rusterisk-machine.service") $(grep -c '^WantedBy=multi-user.target$' "$m/rusterisk-machine.service") $(grep -cE '^(Requires|RequiredBy|Requisite|RequisiteOf|BindsTo|PartOf|OnFailure)=' "$m/rusterisk-machine.service")" '1 1 1 1 0'
want 'the file for tmpfiles names each folder and each file of a key with its owner and mode' "$(conf | tr '\n' '|')" 'd /etc/rusterisk 0700 root root -|d /var/lib/rusterisk 0700 root root -|d /var/lib/rusterisk/trial 0755 root root -|d /var/lib/rusterisk/copies 0700 root root 7d|d /var/lib/rusterisk/server 0700 10001 10001 -|d /var/lib/rusterisk/engine 0700 10002 10002 -|d /var/lib/rusterisk/voicemail 2750 10002 10001 -|d /var/lib/rusterisk/tls 0755 root root -|d /var/lib/rusterisk/tls/phones 2750 10005 10004 -|d /var/lib/rusterisk/tls/web 2750 10005 10003 -|d /var/lib/rusterisk/certificates 0700 10005 10005 -|d /var/lib/rusterisk/certificates-state 0755 10005 10005 -|f /etc/rusterisk/apns-key.p8 0400 10001 10001 -|f /etc/rusterisk/fcm-key.json 0400 10001 10001 -|f /etc/rusterisk/smtp-password 0400 10001 10001 -|f /etc/rusterisk/smtp-ca.pem 0400 10001 10001 -|'
taken=$(sed -n -e 's/^ *source: \(\/var\/lib\/rusterisk\/.*\)$/d \1/p' -e 's/^ *file: \(\/etc\/rusterisk\/.*\)$/f \1/p' "$from/compose.yaml" | sort -u)
want 'every folder and every key that the compose file takes from the machine is in it' "$(grep -c . <<< "$taken") $(while read -r kind place; do conf | grep -q "^$kind $place " || echo "$place"; done <<< "$taken")" '11 '
user_of() { sed -n "/^  $1:\$/,/^    user: /s/^    user: \"\\(.*\\):\\(.*\\)\"\$/\\1 \\2/p" "$from/compose.yaml"; }
want 'the folder of the server, the folder of the engine and the keys belong to the users that the compose file gives these two' "$(conf | awk '$2 == "/var/lib/rusterisk/server" || $2 == "/var/lib/rusterisk/engine" || $1 == "f" { print $4, $5 }' | tr '\n' '|')" "$(user_of server)|$(user_of engine)|$(user_of server)|$(user_of server)|$(user_of server)|$(user_of server)|"
want 'the engine writes the messages, and the server is in the group that can read them' "$(conf | awk '$2 == "/var/lib/rusterisk/voicemail" { print $3, $4, $5 }')" "2750 $(user_of engine | cut -d' ' -f1) $(user_of server | cut -d' ' -f2)"
want 'Docker keeps the containers while it starts again itself' "$(jq -c . "$m/daemon.json" 2>&1)" '{"live-restore":true}'
want 'the file for sysctl has the one setting, so that the engine gets the buffer for sending that it asks for' "$(grep -v '^#' "$m/sysctl.conf" | tr '\n' '|')" 'net.core.wmem_max = 1048576|'
# The guide, by its text: what it shows, installs and names is what the files beside it have.
g=$from/GUIDE.md
want 'the guide says in its first lines that it is not for use yet' "$(sed -n 3p "$g" | cut -c1-20)" '**NOT FOR USE YET.**'
want 'the folders and keys that it shows have the owners and modes of the file for tmpfiles' "$(grep -E '^    [0-9]{3,4} [0-9]+ [0-9]+ ' "$g" | sed 's/^    //' | sort | tr '\n' '|')" "$(conf | awk '{ sub(/^0/, "", $3); gsub(/root/, "0"); p = $2; if (p == "/var/lib/rusterisk") p = "."; sub(/^\/var\/lib\/rusterisk\//, "", p); print $3, $4, $5, p }' | sort | tr '\n' '|')"
want 'the setting that it shows is the line of the file for sysctl' "$(grep -cxF "It says \`$(grep -v '^#' "$m/sysctl.conf")\`." "$g")" 1
want 'every file that it installs is beside it' "$(grep -o 'deploy/[a-z][a-z./-]*' "$g" | sed 's/[.]$//' | sort -u | while read -r it; do [ -e "$from/${it#deploy/}" ] || echo "$it"; done)" ''
want 'every line of .env that it names is in the example' "$(grep -oE '`(RUSTERISK_[A-Z_]+|[A-Z]+_IMAGE|COMPOSE_FILE)`' "$g" | tr -d '`' | sort -u | while read -r it; do grep -q "^$it=" "$from/example.env" || echo "$it"; done)" ''
want 'the lines of .env that have a value after it are as many as it says' "$(( $(sed -n '/^### 5.2 /,/^### 5.3 /p' "$g" | grep -E '^\| `' | grep -vE '\| (Nothing\.|Leave it as it is)' | grep -oE '`(RUSTERISK_[A-Z_]+|[A-Z]+_IMAGE)`' | sort -u | grep -c .) + $(grep -c '^[A-Z_]*=.' "$from/example.env") ))" "$(sed -n 's/^It shows \([0-9]*\) lines\..*/\1/p' "$g")"
want 'it starts no service together with another, and takes the lock of the scripts for each start' "$(grep -c 'docker compose up' "$g") $(grep 'docker compose up' "$g" | grep -vcE 'flock /etc/rusterisk docker compose up -d --no-deps( --force-recreate)?( -t 30)? [a-z]+')" "$(grep -c 'docker compose up' "$g") 0"
want 'whenever it starts the server again by hand, that takes the lock of the scripts, touches nothing else and gives the server 30 s to end' "$(grep -c 'docker compose restart' "$g") $(grep 'docker compose restart' "$g" | grep -vcE 'flock /etc/rusterisk docker compose restart --no-deps -t 30 server')" "$(grep -c 'docker compose restart' "$g") 0"
want 'every link inside it leads to a heading that it has' "$(grep -oE '\]\(#[^)]*\)' "$g" | sed -e 's/^](#//' -e 's/)$//' | sort -u | while read -r it; do grep -E '^#{1,6} ' "$g" | sed -E 's/^#+ //' | tr '[:upper:]' '[:lower:]' | sed -e 's/[^a-z0-9 _-]//g' -e 's/ /-/g' | grep -cxF -- "$it"; done | tr '\n' ' ')" '1 1 1 1 1 1 1 1 1 1 1 1 '
want 'the list in its last part names every step that is marked as planned, and no other' "$(sed -n '/^## 14\. What comes later$/,/^### 14\.1 /p' "$g" | grep '^| ' | awk -F'|' 'NR > 1 { print $3 }' | tr ',' '\n' | tr -d ' ' | grep . | sort -u | tr '\n' ' ')" "$(awk '/^## 1\. / { on = 1 } /^## 14\. / { on = 0 } on && /^##+ [0-9]/ { id = $2; sub(/\.$/, "", id) } on && /\*\*Planned/ { print id }' "$g" | sort -u | tr '\n' ' ')"
want 'every sentence of a script that it shows is one that a script says' "$(grep -oE '`[A-Z][A-Za-z,. ]* [A-Za-z,. ]*`' "$g" | tr -d '`' | sort -u | while IFS= read -r it; do grep -qF -- "$it" "$from/update-server" "$from/back-server" "$from/replace" && echo yes || echo "no: $it"; done | tr '\n' ' ')" 'yes yes yes yes yes '
want 'update-server gives the server 30 s to end, each time' "$(grep -cE 'docker compose (stop|restart) ' "$from/update-server")" "$(grep -cE 'docker compose (stop -t 30|restart --no-deps -t 30) server' "$from/update-server")"

if only update-server; then
for n in $(seq 3 "$(lines update-server)"); do fresh; part "$n" update-server "$N"; by_file; want "update, power cut after line $n" "$(state)" "$OLD"; done
for f in pull 'compose stop' check-database 'compose up' 'server calls'; do
  fresh; export FAIL=$f; update && want "update when '$f' fails" went-on stopped; again; by_word; want "update when '$f' fails, then what it says" "$(state)" "$OLD"; done
for n in 1 2 3 4 5; do fresh; export STOP_AT=$n; update && want "update, stop at sync $n" went-on stopped; again; by_word; want "update, stopped by hand at sync $n, then what it says" "$(state)" "$OLD"; done
fresh; echo 'of old-data' > "$d/rusterisk.db-journal"; update; want 'a journal that is not empty' $? 1; has 'and it says that the server did not end cleanly' "$W/out" 'The server did not end cleanly: its database has a journal that is not empty.'; want 'and its last line names the command, and the log if this comes again' "$(tail -1 "$W/out")" 'The old server is stopped or is being stopped, its data is as it was. Type: docker compose restart --no-deps -t 30 server   Then begin again.   If this comes again: docker compose logs server'; by_word; want 'and then what it says' "$(state)" "$OLD"
fresh; : > "$d/rusterisk.db-wal"; update; want 'a journal of the other kind' $? 1; has 'and it says that somebody has to be asked' "$W/out" 'ask before you try again'; by_word; want 'and then what it says' "$(state)" "$OLD"
fresh; echo BAD > "$d/rusterisk.db"; update; want 'a damaged database' $? 1; want 'and there is no trial' "$(state)" 'no r/s r/s [BAD ] '
for i in r/n:latest r/n "$N;x" "r/n@sha256:12" ''; do fresh; "$BASH" "$W/update-server" "$i" > "$W/out" 2>&1; want "update to '$i'" $? 1; want 'and nothing happened' "$(state)$(cat "$W/log")" "$OLD"; want 'and the line of the stop names no command' "$(grep -c '^STOPPED at line [0-9]*\.$' "$W/out")" 1; done
fresh; "$BASH" "$W/update-server" "$O" > "$W/out" 2>&1; want 'the image that runs is no update' $? 1; want 'and nothing happened' "$(state)$(cat "$W/log")" "$OLD"
left() { local f n=0; for f in "$c"/next.db "$d"/before.new "$d"/before.new-journal; do if test -e "$f"; then n=$((n+1)); fi; done; echo "$n"; }
for x in 1 2; do fresh; export FULL_AT=$x; update; want "the disk is full at copy $x" "$? $(state) $(left)" '1 no r/s r/s [old-data ]  0'; want 'and the older copy is there' "$(cat "$c/before.db")" last-month; done
fresh; export FAIL=check-database; update; want 'a check that refuses leaves no copy' "$? $(left)" '1 0'
fresh; update; want 'a good end leaves none either' "$? $(left)" '0 0'
older() { "$BASH" "$W/update-server" "$O" > "$W/out" 2>&1; }
fresh; update; rm "${t:?}"; : > "$d/rusterisk.db-journal"; older; want 'an older image that cannot read the database' "$? $(state)" '1 no r/n r/n [old-data changed ] '; has 'and it names both ways' "$W/out" 'To go on with the data of today: docker compose restart --no-deps -t 30 server   To go back to the data from before the last update, which sets aside everything since: ./back-server restore'; want 'and the copy from before is there' "$(cat "$c/before.db") $(cat "$c/image")" "old-data SERVER_IMAGE=$O"
SAY=no back restore; want 'restore without yes' "$? $(state)" '1 no r/n r/n [old-data changed ] '; want 'and it does not say that the copy has gone' "$(tail -1 "$W/out")" 'Nothing was changed.'; back restore; want 'restore still works' "$? $(state)" "0 ${OLD}waits"
fresh; update; rm "${t:?}"; : > "$d/rusterisk.db-journal"; printf 'old-data\nsince\n' > "$d/rusterisk.db"; older; want 'an older image that can read it is an update' "$? $(state)" '0 yes r/s r/s [old-data since ] trial'; has 'and it says what comes back' "$W/out" 'come back with it'; want 'and the copy is from just before' "$(tr '\n' ' ' < "$c/before.db")$(cat "$c/image")" "old-data since SERVER_IMAGE=$N"
back; want 'and back from there' "$? $(state)" '0 yes r/n r/n [old-data since changed ] '
fresh; update; rm "${t:?}" "${c:?}/before.db"; : > "$d/rusterisk.db-journal"; older; want 'the same when the copy has gone' "$? $(state)" '1 no r/n r/n [old-data changed ] '; has 'and it names only what is there' "$W/out" 'docker compose restart --no-deps -t 30 server   Then begin again'; by_word; want 'and then what it says' "$(state)" "$NEW"
fresh; update; rm "${t:?}" "${c:?}/before.db"; : > "$d/rusterisk.db-journal"; printf 'old-data\nsince\n' > "$d/rusterisk.db"; older; want 'without its copy an older image that can read it is an update too' "$? $(state)" '0 yes r/s r/s [old-data since ] trial'
fresh; export SPOILS=1; update; back; want 'a check that writes into the database itself does not reach the copy' "$? $(state)" "0 $OLD"
fresh; export TWO_DISKS=1; update; want 'trial and copies on two file systems' $? 1; want 'and there is no trial' "$(state)" 'no r/s r/s [old-data ] '; by_word; want 'and then what it says' "$(state)" "$OLD"
fresh; update; want update $? 0; want 'the new one is on trial' "$(state)" "${NEW}trial"
want 'nothing else lies beside the database' "$(ls "$d" | tr '\n' ' ')" 'machine rusterisk.db rusterisk.db-journal '; want 'the copy is as it was' "$(cat "$c/before.db")" old-data
echo "$L" >> "$W/local"; "$BASH" "$W/update-server" "$L" > "$W/out" 2>&1; want 'no second trial' $? 1; has 'and it names both ways' "$W/out" "Nothing was changed. A trial is on, the pages are shut. Good: rm $t && sync   Not good: ./back-server"; want 'and nothing happened' "$(state)" "${NEW}trial"
fresh; export AWAY=1; echo "$N" >> "$W/local"; update; want 'an image that is here needs no registry' $? 0
fresh; export SERVER_IMAGE=$L; update; want 'a variable of the shell does not count' "$(state)" "${NEW}trial"
fresh; export RUSTERISK_PLACE=office COMPOSE_PROJECT_NAME=other COMPOSE_FILE=other.yaml; update; unset RUSTERISK_PLACE COMPOSE_PROJECT_NAME COMPOSE_FILE; want 'nor does a setting of the shell, or what it says about Compose: Docker gets none of it, and the name of the one compose file' "$(state) $({ tr '\n' ' ' < "$W/shell"; } 2> /dev/null)" "${NEW}trial "
fresh; export CALLS=9; update; want 'a call to 000 does not stop it' $? 0
fresh; export CALLS=1; update; want 'an engine without a site does' $? 1; has 'and it names the log before the way back' "$W/out" 'is in its log, which going back throws away: docker compose logs server   Then: ./back-server'
fresh; export CALLS=10; update; want 'the same during a call to 000' $? 1; has 'and it says' "$W/out" ./back-server
fresh; export CALLS=11; update; want 'and so does an engine that says that it does not have the site' "$? $(state)" "1 ${NEW}trial"; has 'and it says' "$W/out" ./back-server
fresh; export HANGS=r/n; update; want 'the wait for a new server that is not healthy ends with 0 and without a word: update-server stops' "$? $(state)" "1 ${NEW}trial"; has 'and it says what Docker says' "$W/out" 'Docker does not call the server healthy.'; unset HANGS; by_word; want 'and then what it says' "$(state)" "$OLD"
fresh; export BAD_FILE=1; update; want 'compose.yaml or .env is not right: update-server stops before it asks or stops anything' "$? $(state)$(cat "$W/log")" "1 ${OLD}docker compose config --quiet"; want 'and its last lines say where, which command that was, and that nothing was changed' "$(tail -3 "$W/out" | tr '\n' '|')" "required variable RUSTERISK_PLACE is missing a value|STOPPED at line $(grep -n '; docker compose config --quiet; next=\$usage ' "$from/update-server" | cut -d : -f 1): docker compose config --quiet|Nothing was changed. compose.yaml or .env is not right, and the lines above say where.|"
fresh; echo "$TRY" > "$W/lock"; update; want 'update-server while another of the three scripts works' "$? $(state)$(cat "$W/log")" "1 $OLD"; want 'and all that it says is to wait for that one' "$(cat "$W/out")" "$wait_for"
fresh; export MEANWHILE_AT=check-database MEANWHILE="update-server $N"; update; want 'update-server is typed again while the first one checks the database: the first ends as it does alone' "$? $(state) $(cat "$c/before.db")" "0 ${NEW}trial old-data"; want 'and the second one only says to wait' "$(second) $(cat "$W/out2")" "1 $wait_for"
fresh; export MEANWHILE_AT=check-database MEANWHILE="replace engine $F"; update; want 'replace is typed while update-server checks the database: the update ends as it does alone, and no engine is replaced' "$? $(state) $(engine)" "0 ${NEW}trial r/e r/e"; want 'and replace only says to wait' "$(second) $(cat "$W/out2")" "1 $wait_for"
fresh; export MEANWHILE_AT='compose up' MEANWHILE=back-server; update; want 'back-server is typed while the new server starts: the update ends as it does alone' "$? $(state)" "0 ${NEW}trial"; want 'and back-server only says to wait' "$(second) $(cat "$W/out2")" "1 $wait_for"
fresh; export SLOW=1; update && want 'update, stopped by hand while Docker stops the server' went-on stopped; unset SLOW; has 'and it says so' "$W/out" 'STOPPED by hand.'; has 'and that the server may still be at it' "$W/out" 'is stopped or is being stopped'
by_word; later; want 'then what it says, at once: the old server runs' "$(state)" "$OLD"
fresh; export SLOW=1; update; unset SLOW; by_file; later; want 'or by the guide, at once' "$(state)" "$OLD"
fresh; export SLOW=1; update; unset SLOW; update; later; want 'or the same update again, at once' "$(state)" "${NEW}trial"

fi
if only back-server update-server; then
for n in $(seq 3 "$(lines back-server)"); do
  fresh; update; part "$n" back-server; by_file; want "back, power cut after line $n, then by the guide" "$(state)" "$OLD"
  want 'and the pages were shut' "$(cat "$W/opened" 2> /dev/null)" ''
  fresh; update; rm "${d:?}/rusterisk.db"; part "$n" back-server; if [ -e "$t" ]; then back; fi; want "back without a database, power cut after line $n" "$(state)" "$OLD"
  fresh; update; rm "${t:?}"; part "$n" back-server restore; back restore; want "restore, power cut after line $n, then the same command again" "$(state)" "${OLD}waits"; done
for how in '' restore; do
  for f in 'compose rm' 'compose up' 'server calls'; do
    fresh; update; if [ -n "$how" ]; then rm "${t:?}"; fi; export FAIL=$f; back $how && want "back $how when '$f' fails" went-on stopped
    again; by_word; want "back $how when '$f' fails, then what it says" "$(state)" "$OLD${how:+waits}"; done
  for n in 1 2 3 4 ${how:+5 6}; do
    fresh; update; rm "${W:?}/syncs"; if [ -n "$how" ]; then rm "${t:?}"; fi; export STOP_AT=$n; back $how && want "back $how, stop at sync $n" went-on stopped
    again; if [ -e "$t" ] || [ -n "$how" ]; then by_word; fi; want "back $how, stopped by hand at sync $n, then what it says" "$(state)" "$OLD${how:+waits}"; done; done
fresh; update; rm "${t:?}"; want 'a good end' "$(state)" "$NEW"
back; want 'back is refused then' $? 1; want 'and changes nothing' "$(state)" "$NEW"; has 'and names the way' "$W/out" './back-server restore'; want 'and the stop names the line that looks for the trial' "$(grep -c "^STOPPED at line $(grep -n '^ours || false$' "$from/back-server" | cut -d : -f 1)\.\$" "$W/out")" 1; want 'and says nothing about calls' "$(grep -c 'Calls to 000' "$W/out")" 0
touch "$t"; back; want 'also with a trial made by hand' $? 1; want 'and changes nothing' "$(state)" "${NEW}trial"; has 'and names the way' "$W/out" './back-server restore'
SAY=no back restore; want 'restore without yes changes nothing' "$? $(state)" "1 ${NEW}trial"; want 'and it does not say that the copy has gone' "$(tail -1 "$W/out")" 'Nothing was changed.'; back restore; want 'restore' $? 0; want 'and the data waits' "$(state)" "${OLD}waits"; has 'and says what comes next' "$W/out" 'restored ACCOUNT'; want 'and its last line says what that data does not have' "$(tail -1 "$W/out")" 'Calls to 000 since the update are not in the data that is back now. So no ./replace within an hour from now, whatever it says, unless you know that there was none.'
back restore; want 'a second restore is refused' $? 1; want 'and changes nothing' "$(state)" "${OLD}waits"; back; want 'and so is back' $? 1
fresh; update; back restore; want 'restore during a trial shuts nothing' "$(state)" "$OLD"
fresh; update; back; want 'back, and its last line says what the data that is back does not have' "$? $(tail -1 "$W/out")" '0 Calls to 000 since the update are not in the data that is back now. So no ./replace within an hour from now, whatever it says, unless you know that there was none.'
back; want 'a second back is refused' $? 1; want 'and changes nothing' "$(state)" "$OLD"
fresh; update; export FAIL='compose up'; back; want 'back when the old server does not come up' $? 1; has 'and it names the log' "$W/out" 'The old server did not come up. The reason is in the lines above or in: docker compose logs server'; has 'and the line that failed' "$W/out" 'STOPPED at line'
fresh; update; rm "${d:?}/rusterisk.db" "${c:?}/before.db"; touch "$c/after.db"; back; want 'back without any database' $? 1; has 'and it names only the restore' "$W/out" 'What is left is a restore from the snapshot'; want 'and no command that does nothing there' "$(grep -c 'docker compose restart' "$W/out")" 0
fresh; touch "$t"; back; want 'the copy of last month' $? 1; want 'and changes nothing' "$(state)" "${OLD}trial"
for x in before.db image; do
  fresh; update; rm "${c:?}/${x:?}"; back; want "$x has gone" $? 1; want 'and nothing happened' "$(state)" "${NEW}trial"; has 'and it names the snapshot' "$W/out" snapshot
  fresh; update; rm "${t:?}" "${c:?}/${x:?}"; back restore; want "restore, $x has gone" $? 1; want 'and nothing happened' "$(state)" "$NEW"; has 'and it names the snapshot' "$W/out" snapshot; done
fresh; export FAIL='compose stop'; update; again; back restore; want 'restore after an update that did not begin' "$(state)" 'yes r/l r/l [last-month ] waits'
fresh; export FAIL=check-database; update; again; by_word; echo since >> "$d/rusterisk.db"; back restore; want 'restore after an update that stopped at the check is that of the update before' "$? $(state)" '0 yes r/l r/l [last-month ] waits'
for n in $(seq 3 "$(lines update-server)"); do   # the same for every power cut before there was a trial, once the copy of last month is gone
  fresh; part "$n" update-server "$N"; if [ -e "$t" ] || [ -e "$c/after.db" ]; then continue; fi; docker compose restart --no-deps -t 30 server; echo since >> "$d/rusterisk.db"
  back restore; want "restore after an update with a power cut after line $n" "$? $(state)" '1 yes r/s r/s [old-data since ] '; done
fresh; part "$(grep -n '^mv "$copies/next.db" "$copies/before.db"' "$from/update-server" | cut -d : -f 1)" update-server "$N"; docker compose restart --no-deps -t 30 server
back restore; want 'restore after an update that had put its copy away and never started its server' "$? $(state)" "1 $OLD"; has 'and it says so' "$W/out" 'The update never started its server, so there is nothing to put back'; want 'and not that the copy has gone' "$(grep -c 'is not there any more' "$W/out")" 0
for x in 1 10 11; do fresh; update; export CALLS=$x; back; want "back, and calls says $x" "$? $(state)" "1 ${OLD}trial"; has 'and it says why the pages stay shut' "$W/out" 'The engine is not there or does not have its site yet'; has 'and where to look' "$W/out" 'docker compose logs server'; again; by_word; want 'then what it says' "$(state)" "$OLD"; done
fresh; update; export HANGS=r/s; back; want 'the wait for an old server that is not healthy ends with 0 and without a word: the pages stay shut' "$? $(state)" "1 ${OLD}trial"; has 'and it says what Docker says' "$W/out" 'Docker does not call the server healthy.'; has 'and where the reason is' "$W/out" 'The old server did not come up.'; unset HANGS; by_word; want 'and then what it says' "$(state)" "$OLD"
fresh; update; export CALLS=9; back; want 'back during a call to 000' "$? $(state)" "0 $OLD"
want 'restore waits 5 minutes for its yes' "$(grep -c '^  began=$SECONDS; read -t 300 -rp "This puts back the data of $when, .* Type yes: " answer || { .*test $((SECONDS - began)) -lt 300 || next=.*; false; }; test "$answer" = yes$' "$from/back-server")" 1
fresh; update; rm "${t:?}"; late back-server restore; want 'a yes that comes after the time of the question of restore: nothing is put back, and the lock is free' "$? $(state) $(cat "$W/lock" 2> /dev/null)" "1 $NEW "; want 'and its last line says how long the question waits' "$(tail -1 "$W/out")" 'Nothing was changed. The question waits for 5 minutes, and no answer came. Begin again, so that it says what is so now.'
fresh; update; rm "${t:?}"; shown back-server restore; want 'at a terminal where nobody types, the line of the question of restore is ended before the stop is named' "$(grep -c 'Type yes: $' "$W/out") $(grep -c '^STOPPED at line [0-9]*\.$' "$W/out") $(tail -1 "$W/out")" '1 1 Nothing was changed. The question waits for 5 minutes, and no answer came. Begin again, so that it says what is so now.'
fresh; update; : > "$W/log"; export BAD_FILE=1; back; want 'compose.yaml or .env is not right while a trial is on: back-server stops before it removes the new server' "$? $(state)$(cat "$W/log")" "1 ${NEW}trialdocker compose config --quiet"; has 'and it says so' "$W/out" 'Nothing was changed. compose.yaml or .env is not right, and the lines above say where.'; unset BAD_FILE; back; want 'and once they are right, the same command goes back' "$? $(state)" "0 $OLD"
for how in '' restore; do fresh; update; if [ -n "$how" ]; then rm "${t:?}"; fi; : > "$W/log"; echo "$TRY" > "$W/lock"; back $how; want "back-server $how while another of the three scripts works" "$? $(state)$(cat "$W/log")" "1 $NEW$([ -n "$how" ] || echo trial)"; want 'and all that it says is to wait for that one' "$(cat "$W/out")" "$wait_for"; done
fresh; update; export MEANWHILE_AT='compose up' MEANWHILE="update-server $L"; back; want 'update-server is typed while the old server starts: back-server ends as it does alone' "$? $(state)" "0 $OLD"; want 'and update-server only says to wait' "$(second) $(cat "$W/out2")" "1 $wait_for"
fresh; update; rm "${t:?}"; export MEANWHILE_AT=question MEANWHILE="replace engine $F"; back restore; want 'while restore waits for its yes, replace works in a second window, and restore goes on after the yes' "$? $(second) $(state) $(engine)" "0 0 ${OLD}waits r/f r/f"
fresh; update; rm "${t:?}"; : > "$d/rusterisk.db-journal"; export MEANWHILE_AT=question MEANWHILE="update-server $L"; back restore; want 'an update goes on trial while restore waits for its yes: restore puts nothing back' "$? $(second) $(state)" '1 0 yes r/l r/l [old-data changed ] trial'; has 'and it says to begin again' "$W/out" 'The trial or the copy from before the update is not as it was at the question. Begin again'
fresh; update; rm "${t:?}"; export MEANWHILE_AT=question MEANWHILE=busy; back restore; want 'another script is at work when restore gets its yes: restore puts nothing back' "$? $(state)" "1 $NEW"; want 'and its last line says to wait for that one' "$(tail -1 "$W/out")" "$wait_for"
fresh; update; for x in restor -h now; do back "$x"; want "back-server $x" $? 1; want 'and nothing happened' "$(state)" "${NEW}trial"; done
fresh; update; rm "${t:?}"; export SERVER_IMAGE=$L; back restore; want 'a variable of the shell does not count' "$(state)" "${OLD}waits"
fresh; update; rm "${t:?}"; export RUSTERISK_PLACE=office COMPOSE_PROJECT_NAME=other COMPOSE_FILE=other.yaml; back restore; unset RUSTERISK_PLACE COMPOSE_PROJECT_NAME COMPOSE_FILE; want 'nor does a setting of the shell, or what it says about Compose: Docker gets none of it, and the name of the one compose file' "$(state) $({ tr '\n' ' ' < "$W/shell"; } 2> /dev/null)" "${OLD}waits "

fi
if only replace; then
for s in nobody server Server SERVER '.*' ''; do fresh; swap yes "$s" "$F"; want "replace $s" $? 1; want 'and nothing happened' "$(engine) $(grep -c compose "$W/log")" 'r/e r/e 0'; want 'and the line of the stop names no command' "$(grep -c '^STOPPED at line [0-9]*\.$' "$W/out")" 1; has 'and it says what there is' "$W/out" ./update-server; done
for i in r/f:latest r/f 'r/f@sha256:12' ''; do fresh; swap yes engine "$i"; want "replace engine '$i'" $? 1; want 'and nothing happened' "$(engine)" 'r/e r/e'; done
fresh; swap no engine "$F"; want 'without yes' "$? $(engine)" '1 r/e r/e'; has 'the way back is named before' "$W/out" "For going back: ./replace engine $E"; has 'and the hour in the question' "$from/replace" "if runs; then cuts=yes; hour='Not within an hour after a call to 000. '"; want 'which asks for a yes, and waits 5 minutes for it' "$(grep -c '^began=$SECONDS; read -t 300 -rp "${hour}Type yes: " answer || { .*test $((SECONDS - began)) -lt 300 || next=.*; false; }; test "$answer" = yes$' "$from/replace")" 1
fresh; "$BASH" "$W/replace" engine "$F" < /dev/null > "$W/out" 2>&1; want 'a question that nobody can answer: nothing is replaced, and nothing is said about 5 minutes' "$? $(engine) $(tail -1 "$W/out")" '1 r/e r/e Nothing was changed.'
fresh; swap yes engine "$F"; want 'with yes' "$? $(engine)" '0 r/f r/f'; has 'the way back is named after' "$W/out" "Let two phones call each other. If they do not hear each other: ./replace engine $E"
has 'and it says what that ends' "$W/out" 'This ends every call that is up.'; want 'and nothing about desk phones or pages' "$(grep -c 'desk phone\|page' "$W/out")" 0
export AWAY=1; swap yes engine "$E"; want 'going back without the registry' "$? $(engine)" '0 r/e r/e'
fresh; export CALLS=9; swap yes engine "$F"; want 'a call to 000 is up' "$? $(engine)" '1 r/e r/e'; has 'and it says so' "$W/out" 'while a call to 000 is up'; want 'without a question' "$(wc -l < "$W/asked" | tr -d ' ')" 1
fresh; export CALLS=9 FROM_ASK=2; swap yes engine "$F"; want 'a call to 000 comes during the question' "$? $(engine)" '1 r/e r/e'; has 'and it says so' "$W/out" 'while a call to 000 is up'
fresh; export CALLS=9 FROM_ASK=3; swap yes engine "$F"; want 'a call to 000 comes afterwards' "$? $(engine)" '0 r/f r/f'
fresh; export CALLS=1; swap yes engine "$F"; want 'nobody knows' "$? $(engine)" '0 r/f r/f'; has 'and it says so' "$W/out" 'Nobody knows'
fresh; export CALLS=11; swap yes engine "$F"; want 'the engine does not have the site of this server: a person decides, and calls is not asked after the swap' "$? $(engine) $(asks)" '0 r/f r/f 2'; has 'and it says so' "$W/out" 'The engine does not have the site of this server.'; want 'and not that nobody knows' "$(grep -c 'Nobody knows' "$W/out")" 0
fresh; export CALLS=11; swap yes phones "$I"; want 'the same for phones' "$? $(phones)" '0 r/i r/i'; has 'and it says so' "$W/out" 'The engine does not have the site of this server.'
for x in '1 11' '11 1'; do fresh; export AT_FIRST=${x% *} CALLS=${x#* } FROM_ASK=3; swap yes engine "$F"; want "calls said ${x% *} before the swap: the new engine is kept, and calls is not asked again (it would say ${x#* })" "$? $(engine) $(asks)" '0 r/f r/f 2'; done
for x in '11 1' '1 11' '11 0' '0 11'; do fresh; export AT_FIRST=${x% *} CALLS=${x#* } FROM_ASK=2; swap yes engine "$F"; want "calls says ${x% *}, and during the question ${x#* }" "$? $(engine) $(grep -c 'compose up' "$W/log")" '1 r/e r/e 0'; has 'and it says so' "$W/out" 'Begin again'; done
for x in 9 10; do fresh; export AT_FIRST=11 CALLS=$x FROM_ASK=2; swap yes engine "$F"; want "calls says 11, and during the question $x" "$? $(engine) $(grep -c 'compose up' "$W/log")" '1 r/e r/e 0'; has 'and it says so' "$W/out" 'while a call to 000 is up'; done
fresh; export CALLS=11 FROM_ASK=3; swap yes engine "$F"; want 'the new engine does not get the site: the old one is back, and calls was asked once after the swap' "$? $(engine) $(asks)" '1 r/e r/e 3'; has 'and it says so' "$W/out" 'The old one runs again.'
fresh; export CALLS=1 FROM_ASK=3; swap yes engine "$F"; want 'nobody can say whether a call to 000 is up on the new engine: it stays, .env names the old one, and calls was asked once' "$? $(engine) $(asks)" '1 r/f r/e 3'; has 'and it says what .env names, where to look, how to keep it and how to go back' "$W/out" "Nobody can say whether a call to 000 is up on the new engine, so it stays. .env still names the old one. Look: docker compose exec server rusterisk-server calls   Or ask in the office. To keep the new one, once that ends with 0: ./replace engine $F   It runs already, so that ends no call, whatever its question says. To go back: ./replace engine $E"; want 'and it does not say that the old one comes back' "$(grep -c 'The old one' "$W/out")" 0
again; unset FROM_ASK; export CALLS=1; swap yes engine "$E"; want 'and then the way back that it names' "$? $(engine)" '0 r/e r/e'
fresh; export CALLS=1 FROM_ASK=3; swap yes engine "$F"; again; unset FROM_ASK; swap yes engine "$F"; want 'or the same command again, once calls says 0: the new one is kept, .env names it, and it was not started again' "$? $(engine) $(wc -l < "$W/engine.starts" | tr -d ' ')" '0 r/f r/f 1'
for x in 1 10 11; do fresh; export CALLS=$x FROM_ASK=3; swap yes engine "$E"; want "the engine that .env names is healthy, and calls says $x: it stops and starts nothing" "$? $(engine) $(wc -l < "$W/engine.starts" | tr -d ' ')" '1 r/e r/e 0'; has 'and it says so' "$W/out" 'The engine runs, and it is the one that .env names, so there is no other to go back to. It is not started again.'; want 'and its last line names no way back' "$(tail -1 "$W/out" | grep -c './replace')" 0; done
fresh; export SICK=1 CALLS=9 FROM_ASK=3 FAIL='ps --status running'; swap yes engine "$F"; want 'the new engine is not healthy, Docker does not say whether it runs, and calls says 9: it stays' "$? $(engine) $(asks)" '1 r/f r/e 3'
for x in 0 11 1; do fresh; export SICK=1 CALLS=$x FROM_ASK=3; swap yes engine "$F"; want "the new engine is not healthy, and calls says $x: the old one is back" "$? $(engine) $(asks)" '1 r/e r/e 3'; done
fresh; export SICK=1 AT_FIRST=1 CALLS=9 FROM_ASK=3; swap yes engine "$F"; want 'nobody knew, the new engine is not healthy, and calls says 9: it stays' "$? $(engine)" '1 r/f r/e'
for x in 1 9 10 11; do for s in "phones $I r/i" "web $Q r/q" "certificates $D r/d"; do read -r what image i <<< "$s"; fresh; export CALLS=$x FROM_ASK=3; swap yes "$what" "$image"; want "a new one of $what that Docker calls healthy is kept, and calls is not asked about it (it would say $x)" "$? $(of "$what") $(asks)" "0 $i $i 2"; done; done
for s in "phones $I r/h" "web $Q r/p" "certificates $D r/c"; do read -r what image i <<< "$s"; fresh; export SICK=1 CALLS=9 FROM_ASK=3; swap yes "$what" "$image"; want "a new one of $what that Docker does not call healthy: the old one is back at once, and calls is not asked" "$? $(of "$what") $(asks)" "1 $i $i 2"; has 'and it says so' "$W/out" 'The old one runs again.'; done
fresh; export SICK=1; swap yes engine "$F"; want 'the new engine is not healthy: the old one is back' "$? $(engine)" '1 r/e r/e'; has 'and it says so' "$W/out" 'The old one runs again.'; want 'and that is its last line' "$(tail -1 "$W/out") $(grep -c STOPPED "$W/out")" 'The old one runs again. 0'
fresh; export CALLS=10; swap yes engine "$F"; want 'a call to 000 is up, and the engine has another site' "$? $(engine)" '1 r/e r/e'; has 'and it says so' "$W/out" 'while a call to 000 is up'; want 'without a question' "$(wc -l < "$W/asked" | tr -d ' ')" 1
fresh; export CALLS=10 FROM_ASK=2; swap yes engine "$F"; want 'the same comes during the question' "$? $(engine)" '1 r/e r/e'; has 'and it says so' "$W/out" 'while a call to 000 is up'
for x in 9 10; do fresh; export AT_FIRST=1 CALLS=$x FROM_ASK=2; swap yes engine "$F"; want "nobody knows, and during the question calls says $x" "$? $(engine)" '1 r/e r/e'; want 'and nothing was replaced' "$(grep -c 'compose up' "$W/log")" 0; has 'and it says so' "$W/out" 'while a call to 000 is up'; done
for x in 137 1; do fresh; export AT_FIRST=$x CALLS=$((138-x)) FROM_ASK=2; swap yes engine "$F"; want "nobody knows, with another number of Docker ($x first)" "$? $(engine)" '0 r/f r/f'; done
fresh; export CALLS=1 FROM_ASK=2; swap yes engine "$F"; want 'the engine goes away during the question' "$? $(engine)" '1 r/e r/e'; want 'and nothing was replaced' "$(grep -c 'compose up' "$W/log")" 0; has 'and it says so' "$W/out" 'Begin again'
fresh; export AT_FIRST=1 CALLS=0 FROM_ASK=2; swap yes engine "$F"; want 'the engine comes back during the question' "$? $(engine) $(grep -c 'compose up' "$W/log")" '1 r/e r/e 0'; has 'and it says so' "$W/out" 'Begin again'
fresh; export CALLS=1; swap yes engine "$F"; want 'and again, now that the question says so' "$? $(engine)" '0 r/f r/f'
fresh; export CALLS=10 FROM_ASK=3; swap yes engine "$F"; want 'a call to 000 on the new engine without a site is not ended, and calls was asked once after the swap' "$? $(engine) $(asks)" '1 r/f r/e 3'; has 'and it says so, and names the way back' "$W/out" "A call to 000 is up, so engine stays as it is now. When that call is over, type: ./replace engine $E"
for x in 9 10; do fresh; export SICK=1 CALLS=$x FROM_ASK=3; swap yes engine "$F"; want "a call to 000 on a new engine that is not healthy is not ended ($x)" "$? $(engine) $(asks)" '1 r/f r/e 3'; has 'and it names the way back' "$W/out" "When that call is over, type: ./replace engine $E"; done
again; unset SICK FROM_ASK; swap yes engine "$E"; want 'and then what it says' "$? $(engine)" '0 r/e r/e'
fresh; export FAIL='compose up'; swap yes engine "$F"; want 'nothing starts' $? 1; has 'the log is named, and then the way back' "$W/out" "The reason is in the lines above or in: docker compose logs engine   Put it right, then: ./replace engine $E"
fresh; export ENGINE_IMAGE=$L; swap yes engine "$F"; want 'a variable of the shell does not count' "$(engine)" 'r/f r/f'
fresh; export RUSTERISK_PLACE=office COMPOSE_PROJECT_NAME=other COMPOSE_FILE=other.yaml; swap yes engine "$F"; unset RUSTERISK_PLACE COMPOSE_PROJECT_NAME COMPOSE_FILE; want 'nor does a setting of the shell, or what it says about Compose: Docker gets none of it, and the name of the one compose file' "$(engine) $({ tr '\n' ' ' < "$W/shell"; } 2> /dev/null)" 'r/f r/f '
fresh; swap yes phones "$I"; want 'the same for phones' "$? $(phones) $(engine)" '0 r/i r/i r/e r/e'; want 'it looks once more after 12 s' "$(cat "$W/slept")" 12; has 'and it says what that closes' "$W/out" 'This closes the connection of every desk phone. They connect again by themselves.'; has 'and which phones to try' "$W/out" "Let two phones outside the office call each other. If they do not hear each other: ./replace phones $H"
swap yes phones "$H"; want 'and back' "$? $(phones)" '0 r/h r/h'
fresh; swap yes web "$Q"; want 'the same for web' "$? $(of web) $(engine)" '0 r/q r/q r/e r/e'; has 'and it says what that closes' "$W/out" 'This closes every page that is open. It touches no call and no desk phone.'; has 'and what to try' "$W/out" "Open the pages and an app. If one of them does not open: ./replace web $P"
fresh; swap yes certificates "$D"; want 'the same for certificates' "$? $(of certificates) $(engine)" '0 r/d r/d r/e r/e'; has 'and it says that this touches nothing' "$W/out" 'This touches no call, no desk phone and no page.'; want 'and its last line says that it runs, and names the way back' "$(tail -1 "$W/out")" "The new certificates runs. If a mail says that a renewal has failed: ./replace certificates $C"
fresh; export FIXED=1; swap yes engine "$F"; want 'Docker runs the engine with another image than the one that was typed: .env keeps its name' "$? $(engine)" '1 r/e r/e'; has 'and it says so' "$W/out" 'Docker runs engine with another image. The compose file has to take the image from .env.'; has 'and that the old one runs' "$W/out" 'The old one runs again.'
fresh; export FIXED=1; swap yes phones "$I"; want 'the same for phones' "$? $(phones)" '1 r/h r/h'; has 'and it says so' "$W/out" 'Docker runs phones with another image.'
fresh; export MUTE_LATER=1; swap yes engine "$F"; want 'Docker does not answer after the 12 s: nothing is put back for that' "$? $(engine)" '0 r/f r/f'
fresh; export FAIL='compose ps --quiet'; swap yes engine "$F"; want 'Docker does not say what it has started: that does not count as good' $? 1; has 'and the way back is named' "$W/out" "Put it right, then: ./replace engine $E"
fresh; export DIES=1; swap yes engine "$F"; want 'a new engine that ends within 12 s: the old one is back' "$? $(engine) $(cat "$W/engine.up")" '1 r/e r/e yes'; has 'and it says so' "$W/out" 'The old one runs again.'
fresh; echo no > "$W/phones.up"; export CALLS=9; swap yes phones "$I"; want 'phones that do not run are replaced during a call to 000' "$? $(phones)" '0 r/i r/i'; has 'and one sentence says why' "$W/out" 'A call to 000 is up. Nothing of phones runs, so starting it cuts no call and does not have to wait for that call.'; want 'and nothing else about calls, connections or the engine' "$(grep -c 'This closes\|Nobody knows\|does not have the site' "$W/out")" 0
fresh; echo no > "$W/phones.up"; export CALLS=9 FAIL='ps --status running'; swap yes phones "$I"; want 'but not when Docker does not say whether they run' "$? $(phones)" '1 r/h r/h'; has 'and it says so' "$W/out" 'while a call to 000 is up'
for x in 0 1 11; do fresh; echo no > "$W/phones.up"; export CALLS=$x; swap yes phones "$I"; want "nothing of phones runs, and calls says $x: they are replaced" "$? $(phones)" '0 r/i r/i'; has 'and one sentence says what that cuts' "$W/out" 'Nothing of phones runs, so starting it cuts no call.'; want 'and nothing else about calls, connections or the engine' "$(grep -c 'This closes\|Nobody knows\|does not have the site\|A call to 000' "$W/out")" 0; done
fresh; echo no > "$W/engine.up"; export AT_FIRST=1 CALLS=0 FROM_ASK=3; swap yes engine "$F"; want 'nothing of the engine runs, and nobody knows about calls before it is started: it is replaced' "$? $(engine)" '0 r/f r/f'; has 'and one sentence says what that cuts' "$W/out" 'Nothing of engine runs, so starting it cuts no call.'; want 'and nothing else about calls' "$(grep -c 'This ends every call\|Nobody knows' "$W/out")" 0
want 'the question is bare for one that does not run' "$(grep -c '^else cuts=no; hour= ' "$from/replace")" 1
for x in 0 9; do fresh; echo no > "$W/engine.up"; export AT_FIRST=1 CALLS=$x FROM_ASK=3; swap yes engine "$F"; want "nothing of the engine runs, the new one is healthy, and calls then says $x: it is kept, and .env names it" "$? $(engine) $(asks)" '0 r/f r/f 3'; done
for x in 1 10 11; do fresh; echo no > "$W/engine.up"; export AT_FIRST=1 CALLS=$x FROM_ASK=3; swap yes engine "$F"; want "nothing of the engine runs, the new one is healthy, and calls then says $x: it stays, .env names the old one, and the old one is not started" "$? $(engine) $(asks) $(wc -l < "$W/engine.starts" | tr -d ' ')" '1 r/f r/e 3 1'
  has 'and it says so, where to look, how to keep it and when to go back' "$W/out" "The new engine runs. Nothing of the engine ran before it, so it stays, and the old one does not come back by itself. .env still names the old one. What calls says stands above. Look again: docker compose exec server rusterisk-server calls   To keep the new one, once that ends with 0: ./replace engine $F   It runs already, so that ends no call, whatever its question says. To go back, only if the old one is not what had failed, and not while a call to 000 is up: ./replace engine $E"; want 'and not that the old one comes back, or that nobody can say' "$(grep -c 'The old one\|Nobody can say' "$W/out")" 0
  again; unset AT_FIRST FROM_ASK; swap yes engine "$F"; want 'then the command that it names for keeping it, once calls says 0: .env names it, and it was not started again' "$? $(engine) $(wc -l < "$W/engine.starts" | tr -d ' ')" '0 r/f r/f 1'; done
fresh; echo no > "$W/engine.up"; export AT_FIRST=1 CALLS=11 FROM_ASK=3; swap yes engine "$F"; again; unset AT_FIRST FROM_ASK; swap yes engine "$E"; want 'or the way back that it names: the old one runs, and .env names it' "$? $(engine)" '0 r/e r/e'
for x in 0 9; do fresh; echo no > "$W/engine.up"; export AT_FIRST=1 CALLS=$x FROM_ASK=3; swap yes engine "$E"; want "nothing of the engine runs, the one that .env names is healthy, and calls then says $x: it ends well" "$? $(engine) $(asks) $(wc -l < "$W/engine.starts" | tr -d ' ')" '0 r/e r/e 3 1'; done
for x in 1 10 11; do fresh; echo no > "$W/engine.up"; export AT_FIRST=1 CALLS=$x FROM_ASK=3; swap yes engine "$E"; want "nothing of the engine runs, the one that .env names is healthy, and calls then says $x: it stops, and the engine is not started again" "$? $(engine) $(asks) $(wc -l < "$W/engine.starts" | tr -d ' ')" '1 r/e r/e 3 1'; has 'and it says so' "$W/out" 'The engine runs, and it is the one that .env names, so there is no other to go back to. It is not started again.'; want 'and its last line names no way back' "$(tail -1 "$W/out" | grep -c './replace')" 0; done
fresh; echo no > "$W/engine.up"; export SICK=1 QUIET=1 AT_FIRST=1 CALLS=0 FROM_ASK=3; swap yes engine "$F"; want 'nothing of the engine runs, and the new one is not healthy: the old one gets one try, and runs' "$? $(engine) $(cat "$W/engine.up")" '1 r/e r/e yes'; has 'it says that the old one runs' "$W/out" 'The old one runs again.'; want 'and its last line says that nobody has asked about it after that start, and where to look' "$(tail -1 "$W/out")" 'After this start nobody has asked whether the engine has the site of this server. Look: docker compose exec server rusterisk-server calls'
fresh; echo no > "$W/engine.up"; export SICK=1 QUIET=1 ALL_SICK=1 AT_FIRST=1 CALLS=0 FROM_ASK=3; swap yes engine "$F"; want 'nothing of the engine runs, the new one is not healthy and the old one is not either: the last line says so, and nothing says to type a command now' "$? $(tail -1 "$W/out" | cut -c1-33) $(grep -c 'Type now\|nobody has asked' "$W/out")" '1 The old one does not work either. 0'
fresh; swap yes engine "$F"; echo no > "$W/engine.up"; export DIES=1; swap yes engine "$F"; want 'nothing of the engine runs, and the one that .env names is good only when it is started once more: it ends well' "$? $(engine) $(cat "$W/engine.up")" '0 r/f r/f yes'; has 'it says what it did' "$W/out" 'It does not run yet. It is started once more.'; want 'and its last two lines say that nobody has asked about it after that start, and name the test' "$(tail -2 "$W/out" | tr '\n' '|')" 'After this start nobody has asked whether the engine has the site of this server. Look: docker compose exec server rusterisk-server calls|Let two phones call each other. If they do not hear each other: docker compose logs engine|'
fresh; echo no > "$W/phones.up"; export SICK=1 QUIET=1; swap yes phones "$I"; want 'nothing of phones runs, and the new ones are not healthy: the old ones run again, and that is the last line' "$? $(phones) $(tail -1 "$W/out")" '1 r/h r/h The old one runs again.'
for x in '9 0' '0 9' '10 11' '11 10' '9 11' '10 0' '9 1' '1 10' '0 1' '1 0' '0 11'; do fresh; echo no > "$W/phones.up"; export AT_FIRST=${x% *} CALLS=${x#* } FROM_ASK=2; swap yes phones "$I"; want "nothing of phones runs, calls says ${x% *} and after the question ${x#* }: the new phones run" "$? $(phones)" '0 r/i r/i'; done
fresh; echo no > "$W/phones.up"; export RISES=phones; swap yes phones "$I"; want 'something of phones runs after the question, which said that nothing does: nothing is replaced' "$? $(phones) $(grep -c 'compose up' "$W/log")" '1 r/h r/h 0'; has 'and it says so' "$W/out" 'Something of phones runs now, and the question said that nothing does. Begin again, so that the question says what is so now.'
fresh; echo no > "$W/phones.up"; export RISES=phones CALLS=9; swap yes phones "$I"; want 'the same during a call to 000' "$? $(phones) $(grep -c 'compose up' "$W/log")" '1 r/h r/h 0'; has 'and it says so' "$W/out" 'while a call to 000 is up'
fresh; export SICK=1 QUIET=1; swap yes engine "$F"; want 'the wait for a new engine that is not healthy ends with 0 and without a word: the old one is back' "$? $(engine)" '1 r/e r/e'; has 'and it says what Docker says' "$W/out" 'Docker does not call engine healthy.'
fresh; export SICK=1 QUIET=1 CALLS=1; swap yes engine "$F"; want 'the same when nobody knew about calls' "$? $(engine)" '1 r/e r/e'
fresh; export SICK=1 QUIET=1; swap yes phones "$I"; want 'the same for phones' "$? $(phones)" '1 r/h r/h'; has 'and it says what Docker says' "$W/out" 'Docker does not call phones healthy.'
fresh; export SICK=1 QUIET=1; swap yes web "$Q"; want 'the same for web' "$? $(of web)" '1 r/p r/p'
fresh; export SICK=1 QUIET=1 ALL_SICK=1; swap yes engine "$F"; want 'and an old engine that is not healthy either does not run again' $? 1; want 'its last line says so, what that means for a call to 000, where the reason is, and then the command' "$(tail -1 "$W/out")" "The old one does not work either. While no engine runs, no phone of this system can call 000: use a mobile. The reason is in the lines above or in: docker compose logs engine   Put it right, then: ./replace engine $E"; want 'and the script does not say that it runs, or to type that command now' "$(grep -c 'The old one runs again\|Type now' "$W/out")" 0
fresh; export SICK=1 QUIET=1 ALL_SICK=1; swap yes phones "$I"; want 'the same for phones, without a word about 000' "$? $(tail -1 "$W/out")" "1 The old one does not work either. The reason is in the lines above or in: docker compose logs phones   Put it right, then: ./replace phones $H"
fresh; echo no > "$W/engine.up"; export SICK=1 QUIET=1 ALL_SICK=1; swap yes engine "$E"; want 'the engine that .env names is not healthy, and not when it is started once more: its last line names the log, and then the same command' "$? $(tail -1 "$W/out")" "1 It does not work, and it is the one that .env names, so there is no other to go back to. While no engine runs, no phone of this system can call 000: use a mobile. The reason is in the lines above or in: docker compose logs engine   Put it right, then the same command again: ./replace engine $E"; want 'and nothing says to type it now' "$(grep -c 'Type now' "$W/out")" 0
fresh; swap yes engine "$E"; want 'the engine that .env names, typed while it runs: the last line names the log, since the way back would be the same command' "$? $(tail -1 "$W/out")" '0 Let two phones call each other. If they do not hear each other: docker compose logs engine'
fresh; swap yes certificates "$D"; want 'certificates without a health check is taken' "$? $(of certificates)" '0 r/d r/d'
fresh; export BARE=web; swap yes web "$Q"; want 'web without a health check is not' $? 1; has 'and it says what Docker says' "$W/out" 'Docker does not call web healthy.'
fresh; export BAD_FILE=1; swap yes engine "$F"; want 'compose.yaml or .env is not right: replace stops before it asks about calls or for a yes' "$? $(engine) $(cat "$W/log")" '1 r/e r/e docker compose config --quiet'; has 'and it says so' "$W/out" 'Nothing was changed. compose.yaml or .env is not right, and the lines above say where.'; want 'and nothing about a way back or an engine that may be down' "$(grep -c 'For going back\|may be down\|Nobody knows' "$W/out")" 0
fresh; echo "$TRY" > "$W/lock"; swap yes engine "$F"; want 'replace while another of the three scripts works' "$? $(engine)$(cat "$W/log")" '1 r/e r/e'; want 'and all that it says is to wait for that one' "$(cat "$W/out")" "$wait_for"
fresh; export MEANWHILE_AT='compose up' MEANWHILE="replace engine $E"; swap yes engine "$F"; want 'the way back is typed in a second window while replace waits for the new engine: the first ends as it does alone' "$? $(engine) $(wc -l < "$W/engine.starts" | tr -d ' ')" '0 r/f r/f 1'; want 'and the second only says to wait' "$(second) $(cat "$W/out2")" "1 $wait_for"
fresh; export MEANWHILE_AT='compose up' MEANWHILE="update-server $N"; swap yes engine "$F"; want 'update-server is typed while replace waits for the new engine: replace ends as it does alone, and the server is not touched' "$? $(engine) $(state)" "0 r/f r/f $OLD"; want 'and update-server only says to wait' "$(second) $(cat "$W/out2")" "1 $wait_for"
fresh; export MEANWHILE_AT=question MEANWHILE="replace phones $I"; swap yes engine "$F"; want 'while replace waits for its yes, another replace works in a second window, and the first goes on after the yes' "$? $(second) $(engine) $(phones)" '0 0 r/f r/f r/i r/i'
fresh; export MEANWHILE_AT=question MEANWHILE="replace engine $F"; swap yes engine "$F"; want 'the engine is replaced in a second window while the first replace waits for its yes: the first replaces nothing' "$? $(second) $(engine) $(wc -l < "$W/engine.starts" | tr -d ' ')" '1 0 r/f r/f 1'; has 'and it says to begin again' "$W/out" 'Nothing was changed. .env names another image for engine now than at the question. Begin again, so that the way back is right.'
fresh; export MEANWHILE_AT=question MEANWHILE=busy; swap yes engine "$F"; want 'another script is at work when replace gets its yes: nothing is replaced' "$? $(engine) $(grep -c 'compose up' "$W/log")" '1 r/e r/e 0'; want 'and its last line says to wait for that one' "$(tail -1 "$W/out")" "$wait_for"
fresh; export NOT_MADE=1; swap yes engine "$F"; want 'a new engine that cannot be made: the old one runs' "$? $(engine) $(cat "$W/engine.up")" '1 r/e r/e yes'; want 'and was never started anew' "$(wc -l < "$W/engine.starts" | tr -d ' ')" 0; has 'and it says so' "$W/out" 'The old one runs again.'
fresh; export SLOW=1 CALLS=1; swap yes engine "$F"; want 'replace engine, stopped by hand while Docker stops the old one' $? 1; has 'the way back is named' "$W/out" "Type now: ./replace engine $E"; unset SLOW
swap yes engine "$E"; want 'then what it says, at once, while nobody knows about calls: it ends as it does when it is typed late' "$? $(tail -1 "$W/out")" '0 Let two phones call each other. If they do not hear each other: docker compose logs engine'; has 'and it says what it did' "$W/out" 'It does not run yet. It is started once more.'; want 'and at its start it names no way back, because there is none' "$(grep -c 'For going back' "$W/out") $(head -1 "$W/out")" '0 This is the image that .env names for engine, so there is no other to go back to.'; want 'and calls was not asked about an engine of which nothing runs' "$(asks)" 4
later; want 'and the old engine runs' "$(engine) $(cat "$W/engine.up")" 'r/e r/e yes'
fresh; export SLOW=1; swap yes phones "$I"; want 'replace phones, stopped by hand while Docker stops the old ones' $? 1; has 'the way back is named' "$W/out" "Type now: ./replace phones $H"; unset SLOW
swap yes phones "$H"; want 'then what it says, at once, with the server there: it ends well' "$? $(grep -c 'It does not run yet. It is started once more.' "$W/out")" '0 1'; later; want 'and the old phones run' "$(phones) $(cat "$W/phones.up")" 'r/h r/h yes'
fresh; late replace engine "$F"; want 'a yes that comes after the time of the question: nothing is replaced, and the lock is free' "$? $(engine) $(grep -c 'compose up' "$W/log") $(cat "$W/lock" 2> /dev/null)" '1 r/e r/e 0 '; want 'and its last line says how long the question waits' "$(tail -1 "$W/out")" 'Nothing was changed. The question waits for 5 minutes, and no answer came. Begin again, so that it says what is so now.'
fresh; shown replace engine "$F"; want 'at a terminal where nobody types, the line of the question is ended before the stop is named' "$(grep -c 'Type yes: $' "$W/out") $(grep -c '^STOPPED at line [0-9]*\.$' "$W/out") $(tail -1 "$W/out")" '1 1 Nothing was changed. The question waits for 5 minutes, and no answer came. Begin again, so that it says what is so now.'
for n in $(seq 3 "$(lines replace)"); do
  fresh; part "$n" replace engine "$F"; if [ "$(engine)" != 'r/f r/f' ]; then swap yes engine "$F"; fi; want "replace, power cut after line $n, then again" "$(engine)" 'r/f r/f'
  swap yes engine "$E"; want 'and back' "$(engine)" 'r/e r/e'; done
for n in 1 2; do fresh; export STOP_AT=$n; swap yes engine "$F"; want "replace, stopped by hand at sync $n" $? 1; has 'the way back is named' "$W/out" "Type now: ./replace engine $E"; done
fresh; export STOP_AT=1; swap yes engine "$F"; again; want 'stopped before .env' "$(engine)" 'r/f r/e'; swap yes engine "$F"; want 'then again' "$(engine)" 'r/f r/f'; has 'and the way back is still the old one' "$W/out" "For going back: ./replace engine $E"
fi
if only compose.yaml compose.jq example.env; then
# The compose file of an installation. compose.jq is the list of what it says, and these checks hold the file to it as a YAML reader takes it, with no line of .env filled in.
# What Docker reads from the same file, and what it starts from it, is the part "compose" of real/run.sh. These checks need ruby and jq.
f=$from/compose.yaml
as_written() { ruby -ryaml -rjson -e 'puts JSON.generate(YAML.safe_load(STDIN.read, aliases: false))' 2>&1; }       # a YAML file as JSON. A file that takes a part from another place in it is not read
list() { local by=$1; shift; env -i PATH="$PATH" "$@" jq -r --arg by "$by" -f "$from/compose.jq" 2>&1; }           # file|compose [LINES OF .env]: one line for each thing that is not as the list has it
with() { sed -e "$1" "$f" | as_written | list file; }                                                              # SED: the same for the file with one thing changed
want 'the checks of the compose file have ruby and jq' "$(command -v ruby > /dev/null && command -v jq > /dev/null && echo yes)" yes
want 'the compose file says in its first line that it is not for use yet' "$(sed -n 1p "$f")" '# NOT FOR USE YET: it has never run with the real images.'
want 'the compose file has four services' "$(sed -n '/^services:$/,/^networks:$/s/^  \([a-z-]*\):$/\1/p' "$f" | tr '\n' ' ')" 'engine phones web server '
for s in engine phones web server; do want "it takes the image of $s from the line of .env that the scripts change" "$(grep -A1 "^  $s:\$" "$f" | sed -n 2p)" "    image: \${$(echo "$s" | tr '[:lower:]' '[:upper:]')_IMAGE}"; done
want 'each service starts again unless a person has stopped it' "$(grep -c '^    restart: unless-stopped$' "$f") $(grep -c '^ *restart:' "$f")" '4 4'
want 'the two fronts ask for no name, so they get no name server' "$(grep -c '^    dns: \["127.0.0.1"\]$' "$f") $(grep -c '^ *dns' "$f") $(sed -n '/^  phones:$/,/^  server:$/p' "$f" | grep -c '^    dns: ')" '2 2 2'
want 'the name of the site is what .env says or nothing, for the front and for the server' "$(grep -c '^      RUSTERISK_NAME: \${RUSTERISK_NAME:-}$' "$f") $(grep -c 'RUSTERISK_NAME' "$f")" '2 2'
want 'the one line that .env has to have is the place of the machine' "$(grep -o '\${[A-Z_]*:?[^}]*}' "$f" | tr '\n' ' ')" '${RUSTERISK_PLACE:?office or cloud} '
# Each bridge has a fixed network that no phone is on. The ranges are read from where the engine has them, so that a new one there is seen here.
number() { local a b c d; IFS=. read -r a b c d <<< "${1%/*}"; echo $(( (a << 24) | (b << 16) | (c << 8) | d )); }       # the address of a network as one number
touching() {   # NETWORK/BITS ...: every two of them that share an address
  local all=("$@") i j a b bits
  for ((i = 0; i < $#; i++)); do for ((j = i + 1; j < $#; j++)); do
    a=${all[i]}; b=${all[j]}; bits=${a#*/}; [ "${b#*/}" -ge "$bits" ] || bits=${b#*/}
    [ $(( $(number "$a") >> (32 - bits) )) != $(( $(number "$b") >> (32 - bits) )) ] || echo "$a and $b"
  done; done
}
nets=$(sed -n '/^networks:$/,/^volumes:$/s/^        - subnet: //p' "$f" | tr '\n' ' ')
inside=$(sed -n 's/^    (Ipv4Addr::new(\([0-9]*\), \([0-9]*\), \([0-9]*\), \([0-9]*\)), \([0-9]*\)),$/\1.\2.\3.\4\/\5/p' "$here/../crates/engine/src/settings.rs" | tr '\n' ' ')
want 'each bridge has a fixed network' "$nets" '198.18.0.0/28 198.18.0.16/28 198.18.0.32/28 '
want 'the engine names the ranges that are inside an office or a machine' "$inside" '10.0.0.0/8 172.16.0.0/12 192.168.0.0/16 100.64.0.0/10 127.0.0.0/8 169.254.0.0/16 '
# shellcheck disable=SC2086
want 'no phone is on the network of a bridge, and no two bridges share one' "$(touching $nets $inside | tr '\n' ' ')" ''
want 'nothing in it sets a health check, a time to end, an order between services or another first process' "$(grep -cE '^ *(healthcheck|stop_grace_period|stop_signal|depends_on|init|pid):' "$f")" 0
want 'nothing in it is a setting for tests or for development' "$(grep -cE 'RUSTERISK_(TEST_|DEV_LISTEN|SITE_FILE)' "$f")" 0
want 'no container has the folder of the scripts, the one of the copies or the socket of Docker' "$(grep -cE '^ *(source|file): (/|/etc|/etc/rusterisk|/run|/var/run|/var/lib/rusterisk|/var/lib/rusterisk/copies|.*docker\.sock)$' "$f")" 0
want 'the server has the folder that the scripts copy the database from, and only reads the one with the file of a trial' "$(cat "$from/update-server" "$from/back-server" | grep -c '^top=/var/lib/rusterisk; data=\$top/server; copies=\$top/copies; trial=\$top/trial/trial$') $(as_written < "$f" | jq -c '.services.server.volumes | map(select(.target == "/data" or .target == "/trial") | [.source, .target, .read_only])' 2>&1)" '2 [["/var/lib/rusterisk/server","/data",null],["/var/lib/rusterisk/trial","/trial",true]]'
want 'example.env names every line that the compose file reads, and no other but the one for Compose itself' "$(sed -n 's/^\([A-Z_]*\)=.*/\1/p' "$from/example.env" | grep -vx COMPOSE_FILE | sort | tr '\n' ' ')" "$(grep -o '\${[A-Z_]*' "$f" | tr -d '${' | sort -u | tr '\n' ' ')"
want 'and gives none of them a value' "$(grep -cvE '^(#.*|[A-Z_]+=|COMPOSE_FILE=compose\.yaml)?$' "$from/example.env")" 0
want 'its one line with a value names the compose file, so that Compose reads no second one beside it' "$(grep -c '^COMPOSE_FILE=' "$from/example.env") $(grep -cx 'COMPOSE_FILE=compose.yaml' "$from/example.env")" '1 1'
want 'the compose file at the top of the repository says that it is for development' "$(sed -n 1p "$here/../compose.yaml" | cut -c1-17) $(grep -c '^# The compose file of an installation is deploy/compose.yaml\.$' "$here/../compose.yaml")" '# For development 1'
want 'the compose file says what the list has, and nothing else' "$(as_written < "$f" | list file)" ''
# What the list finds, whatever it is: a key or a setting that it does not name, one that is missing, and one that differs.
engine='/^  engine:$/,/^  phones:$/'; phones='/^  phones:$/,/^  web:$/'; web='/^  web:$/,/^  server:$/'
want 'a key that the list does not name is found' "$(with "${web}s/^    user: \"10003:10003\"\$/&${nl}    privileged: true/")" 'services > web > privileged is true, and the list does not name it'
want 'and so is another one' "$(with "${web}s/^    cap_drop: \[ALL\]\$/&${nl}    cap_add: [NET_BIND_SERVICE]/")" 'services > web > cap_add is ["NET_BIND_SERVICE"], and the list does not name it'
want 'a setting that the list does not name is found' "$(with "${engine}s/^      RUSTERISK_LOG: .*/&${nl}      RUSTERISK_TEST_SOCKET: \/tmp\/x/")" 'services > engine > environment > RUSTERISK_TEST_SOCKET is "/tmp/x", and the list does not name it'
want 'and so is one that the list names for another service only' "$(with "${phones}s/^      RUSTERISK_PHONES_NAME: .*/&${nl}      RUSTERISK_URL: \${RUSTERISK_URL:-}/")" 'services > phones > environment > RUSTERISK_URL is "${RUSTERISK_URL:-}", and the list does not name it'
want 'a key that is missing is found' "$(with "${phones}{/^    cpus: 1\$/d;}")" 'services > phones > cpus is not there, and the list has 1'
want 'a value that differs is found' "$(with "${web}s/^    mem_limit: 128m\$/    mem_limit: 256m/")" 'services > web > mem_limit is 268435456, and the list has 134217728'
want 'a mount that does not say whether Docker makes its folder is found' "$(with "${engine}{/^          create_host_path: false\$/d;}")" 'services > engine > volumes > /var/lib/engine > bind > create_host_path is not there, and the list has false'
want 'what stands below the name of a network at a service is found' "$(with "${web}s/^    networks: \[web\]\$/    networks:${nl}      web:${nl}        aliases: [pages]/" | tr '\n' ' ')" 'services > web > networks is not there, and the list has ["web"] services > web > networks > web > aliases is ["pages"], and the list does not name it '
want 'a service that the list does not name is found' "$(with "s/^networks:\$/  other:${nl}    image: registry.example\/other${nl}${nl}&/")" 'services > other > image is "registry.example/other", and the list does not name it'
want 'a key at the top that the list does not name is found' "$(with "s/^name: rusterisk\$/&${nl}include: [more.yaml]/")" 'include is ["more.yaml"], and the list does not name it'
want 'a file that takes a part from another place in it is not read' "$([ -n "$(with "${engine}s/^    cap_drop: \[ALL\]\$/    cap_drop: \&drop [ALL]/;${web}s/^    cap_drop: \[ALL\]\$/    cap_drop: *drop/")" ] && echo refused)" refused
# The same list for what Compose prints. These lines put the file into the forms in which Compose prints it: bytes as text, the two limits, "null" and "{}" for nothing, its own names, and a folder
# that Docker makes or does not make left out, which differs between its releases. The values are the lines of a made-up .env.
made_up=(ENGINE_IMAGE="$E" PHONES_IMAGE="$H" WEB_IMAGE="$Q" SERVER_IMAGE="$O" RUSTERISK_PLACE=cloud RUSTERISK_NAME=pbx.example RUSTERISK_PHONES_NAME=phones.pbx.example RUSTERISK_URL=https://pbx.example)
printed() {   # older|newer [JQ]: the file as that release of Compose prints it, then changed by JQ
  as_written < "$f" | env -i PATH="$PATH" "${made_up[@]}" jq --arg release "$1" '
    walk(if type == "string" and test("^\\$\\{[A-Z_]+(:[-?][^}]*)?\\}$") then ($ENV[capture("^\\$\\{(?<name>[A-Z_]+)").name] // "") else . end)
    | .services |= with_entries(.value |= (. + {command: null, entrypoint: null}
        | .mem_limit |= (rtrimstr("m") | tonumber * 1048576 | tostring) | .memswap_limit |= (rtrimstr("m") | tonumber * 1048576 | tostring) | .ulimits.core = {}
        | (if has("networks") then .networks |= (map({(.): null}) | add) else . end)
        | (if has("secrets") then .secrets |= map(if $release == "older" then {source: .} else {source: ., target: "/run/secrets/\(.)"} end) else . end)
        | .volumes |= map(if .type == "volume" then .volume //= {} elif .bind.create_host_path == ($release == "older") then . else .bind = {} end)))
    | .networks |= with_entries(.key as $own | .value |= ({ipam: {}} + . + {name: "rusterisk_\($own)"})) | .volumes |= with_entries(.value += {name: "rusterisk_\(.key)"}) | .secrets |= with_entries(.value += {name: "rusterisk_\(.key)"})' | jq "${2:-.}"
}
want 'what Compose prints for the same file is taken for the same, in the forms of its older releases and of its newer ones' "$(printed older | list compose "${made_up[@]}")$(printed newer | list compose "${made_up[@]}")" ''
want 'and in it a key that the list does not name is found' "$(printed older '.services.web.privileged = true' | list compose "${made_up[@]}")" 'services > web > privileged is true, and the list does not name it'
want 'a value that Compose has from another place than .env is found' "$(printed newer | list compose "${made_up[@]}" RUSTERISK_NAME=other.example | tr '\n' ' ')" 'services > web > environment > RUSTERISK_NAME is "pbx.example", and the list has "other.example" services > server > environment > RUSTERISK_NAME is "pbx.example", and the list has "other.example" '
want 'a folder that Docker would make, and that the list keeps it from making, is found' "$(printed older '.services.server.volumes |= map(if .target == "/data" then .bind.create_host_path = true else . end)' | list compose "${made_up[@]}")" 'services > server > volumes > /data > bind > create_host_path is true, and the list has false'
fi
echo "$ok checks right, $([ $bad = 0 ] && echo none || echo some) wrong, bash $BASH_VERSION"; exit $bad
