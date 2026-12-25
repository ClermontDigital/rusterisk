# Scripts for the host

Three scripts that replace one container of an installation that runs with `docker compose`. They
lie in `/etc/rusterisk` beside `compose.yaml` and `.env`, and root types them.

    ./update-server NAME@sha256:...    a new server, which is on trial first
    ./back-server                      the server and the data from before, while the new one is on trial
    ./back-server restore              the same, after the pages were open
    ./replace engine|phones|web|certificates NAME@sha256:...

Each stops at the first line that fails, says which line that was, and what to type next. Each asks
Docker first whether `compose.yaml` and `.env` are right, before it asks or stops anything. An image
is always a name with its digest, without a port in the name. Each waits until Docker calls the new
container healthy, and then asks Docker itself whether it is. So the images of the server, `engine`,
`phones` and `web` need a health check.

Only one of the three works at a time. Each takes a lock on the folder `/etc/rusterisk` (`flock`),
and one that finds it taken says so and ends. A script that waits for a yes holds up no other one:
it gives the lock back for that time, and looks again after the yes at what it has read before. It
waits for the yes for 5 minutes. Whatever else starts a container of this installation by itself
has to take the same lock, and wait for it.

After `./back-server`, links in mails that were sent during the trial never work, and voicemail
messages of the last 3 days that nobody has heard are mailed again.

**They are not for use yet,** and each says so in its second line. That line stays until they have
run with the real server and the real engine. "Installation, updates and backups" in
[the contract](../docs/ARCHITECTURE.md) says what the scripts need of the server: the file that says
that it is on trial, and the commands `calls`, `check-database` and `restored`.

## The compose file

`deploy/compose.yaml` is the compose file of an installation, and `deploy/example.env` names every
line of the `.env` beside it. It has four services: `engine`, `phones`, `web` and `server`. The
scripts change the image lines of `.env`, and never the compose file. Neither front publishes its
port yet.

`deploy/compose.jq` is the list of what the file says: for each service its user, its network, its
limits, its mounts and its settings. A key or a setting that the list does not name is a mistake,
whatever it is, so nobody has to think of each one that must not be there. `deploy/try.sh` holds
the file to the list as it is written. `deploy/real/run.sh compose` holds what Compose reads from
it, and what Docker starts from it.

The folders with data are no volumes of Docker. They lie below `/var/lib/rusterisk`, and a person
makes them before the first start. Docker makes none of them, so a folder that is missing stops
its service, and no empty one takes its place.

## Trying them

    deploy/try.sh           every way through the three scripts
    deploy/try.sh breaks    takes each rule out once, in a copy, and expects the checks to notice
    deploy/try.sh breaks replace 1/2    the same for the rules of one file, and for a share of them

`try.sh` needs bash, and ruby and jq for the compose file. It puts stand-ins for `docker`, `flock`, `sync`, `ln`, `cp` and
`sleep` in front of the real ones, so nothing is started and nothing outside a new folder below `$TMPDIR` is
written. It stops each script after every line as a power cut would, lets each command fail, stops
it by hand at every `sync`, and then goes the way that the script names. A line that begins with
`WRONG` means that this way did not lead to a good end.

All right there does not mean that the scripts may be used: the stand-ins only do what their
authors expect of `docker`.

## With the real docker

    sudo deploy/real/run.sh update-server|back-server|replace|docker|compose

**Only on a machine that is thrown away afterwards.** It writes `/etc/rusterisk`,
`/var/lib/rusterisk` and `/var/lib/rusterisk-told`, takes port 80, removes containers and restarts Docker. So it refuses
everywhere but on a runner that GitHub hosts, where it runs with every change. It asks that at
its top, once more right before its first command that changes the machine, and at the start of
each part, so that a piece of it refuses as well. One step fills a
disk: only a file system of its own that holds 1 MiB at most, and with no more than that. `try.sh`
holds all of this.

There the three scripts run as they are, as root, with the real `docker`. The images are stand-ins,
and in the first four parts so is the compose file: three services without a network, `server`, `engine` and `phones`, each
with the health check of the server's image, and none of them waits for another. The run builds
the images from `deploy/real/`: a small program that keeps a text file where the server has its
database, and that answers `calls` and `check-database` as the run tells it. They come from a registry of the run's own, because the
scripts take only a name with its digest.

Each script is ended with KILL after every line, between that line and the next. Each of its
`docker` commands fails once, and Ctrl-C comes while it waits for Docker. Once for each script, the
wait of `compose up` ends with 0 at once, for a container that Docker does not call healthy
(`deploy/real/silent/docker`). Then the run goes the way
that the script or the guide names, at once where a person would type at once. A second script is
typed while the first one waits for Docker, and while it waits for a yes. The part `docker`
looks at what Docker itself does at the places where the scripts count on it, and prints one line
for each.

The part `compose` takes the compose file of an installation as it is, with the same stand-in
images. It holds what Compose reads from that file to the list, looks at each container that Docker
has made from it, takes a folder away to see that Docker does not make it, and runs each of the
three scripts once.

`replace` waits 12 s before it looks once more at what it has started. The run lets these 12 s
pass at once (`deploy/real/quick/sleep`), except in the cases that are about that wait.

This does not show that the real server and the real engine do what the stand-ins do, or that the
compose file of an installation does what this one does. A real power cut is not shown either: in
the run Docker goes on, and what was written stays.
