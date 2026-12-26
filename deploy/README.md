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
port yet. **It is not for use yet,** and says so in its first line, until it has run with the real
images.

`deploy/compose.jq` is the list of what the file says: for each service its user, its network, its
limits, its mounts and its settings. A key or a setting that the list does not name is a mistake,
whatever it is, so nobody has to think of each one that must not be there. `deploy/try.sh` holds
the file to the list as it is written. `deploy/real/run.sh compose` holds what Compose reads from
it, and what Docker starts from it.

The folders with data are no volumes of Docker. They lie below `/var/lib/rusterisk`, and systemd
makes them from `machine/rusterisk.conf`. Docker makes none of them, so a folder that is missing
stops its service. The one exception is `voicemail`, because calls go on without it. At the next start of the machine systemd makes an empty one. A server whose
data is lost then says `other_database`, and changes no phone.

Only `compose.yaml` and `.env` count. `.env` names the compose file, so Compose reads no second
file that lies beside it, and the scripts take no setting and nothing about Compose from the shell.
Each bridge has a fixed network that no phone is on.

The four keys of the server are files in `/etc/rusterisk` from the first day, with owner 10001 and
mode 0400, and empty until they are used. The server reads one only when `.env` names its place.
So the compose file is the same on every machine, and a new one takes its place whole.

## The files of the machine

Five files in `deploy/machine/` set up the machine itself. They are not for use yet either: none
of them has run on the machine of an installation.

| File | Lies in | Does |
|---|---|---|
| `rusterisk.conf` | `/etc/tmpfiles.d` | At every start of the machine, systemd makes the folders of an installation and the files of the keys if they are missing, and puts their owners and modes right. It never changes what is in a file. What lies in `copies` goes after a week |
| `rusterisk-machine.service` | `/etc/systemd/system` | Runs `machine-id` before Docker starts, with no network and no way to write but below `/run`. If it fails, Docker starts all the same |
| `machine-id` | `/etc/rusterisk` | Writes the ID that the machine has in its firmware to `/run/rusterisk/machine`, where the server and the engine read it, or `none` on a machine that has no such ID. An ID of nothing but `0`, `F` and hyphens is printed on more than one machine of its kind, so it counts as `none` too. If the ID is there and cannot be read, it writes nothing |
| `daemon.json` | `/etc/docker` | Containers go on while Docker itself starts again |
| `sysctl.conf` | `/etc/sysctl.d`, as `rusterisk.conf` | So that the engine gets the buffer for sending that it asks for |

`try.sh` holds the file for tmpfiles to the compose file: every folder and every key that the
compose file takes from the machine is in it, with the user that the compose file gives the
service. It runs `machine-id` on a file and a folder of its own.

## The guide

[GUIDE.md](GUIDE.md) leads a person who has never seen the project from a new machine in Google
Cloud to an installation, and then through the work of every month. Each step says what to type
and what shows that it worked. It is not for use yet and says so in its first lines: nobody has
gone through it on a machine. What is not built yet is marked `Planned:` there and is not done
today. Its last part has all of that, with one list of where the other parts name it.

`try.sh` holds the guide to the files beside it. The folders and keys that it shows have the owners
and modes of the file for tmpfiles. The setting that it shows is the line of the file for sysctl.
Every file of `deploy/` that it installs is there. Every line
of `.env` that it names is in `example.env`, and it shows as many lines with a value as the two
files give. It starts no service together with another, each start takes the lock of the scripts,
and so does each time that it starts the server again. Every link inside it leads to a heading
that it has. The list in its last part names every step that is marked as planned, and no other.
Every sentence of a script that it shows is one that a script says. These checks count the links
and the sentences, so one more of either needs its number in `try.sh`.

## Trying them

    deploy/try.sh           every way through the three scripts
    deploy/try.sh breaks    takes each rule out once, in a copy, and expects the checks to notice
    deploy/try.sh breaks replace 1/2    the same for the rules of one file, and for a share of them

`try.sh` needs bash and ruby, and jq for the compose file. Ruby reads that file, and it gives a script a terminal of
its own, so that a question stands on a screen. It puts stand-ins for `docker`, `flock`, `sync`, `ln`, `cp` and `sleep`
in front of the real ones, so nothing is started and nothing outside a new folder below `$TMPDIR` is written.
It stops each script after every line as a power cut would, lets each command fail, stops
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
images. The folders and the files of the keys it lets systemd make from the file for
tmpfiles, it starts the unit that writes the ID of the machine, and it lets the system take the file for sysctl. It holds what Compose reads from that file to the list, looks at each container that Docker
has made from it, takes a folder and the file of a key away to see that Docker makes neither, and
runs each of the three scripts once. It puts a small network of its own beside the machine, with a
listener in it, and looks which container gets an answer from there: the server does, and a front
does not. That network has names of its own. If one of them is there already, the look ends
there, and it takes away only what it has made, after a stop as well.

`replace` waits 12 s before it looks once more at what it has started. The run lets these 12 s
pass at once (`deploy/real/quick/sleep`), except in the cases that are about that wait.

This does not show that the real server and the real engine do what the stand-ins do, or that the
compose file of an installation does what this one does. A real power cut is not shown either: in
the run Docker goes on, and what was written stays.

## What every later release keeps to

The scripts on a machine run the server of the next release and the one of the release before. So
these points bind whoever changes the server later. Where one of them and the contract differ, the
contract counts. **Planned:** a test in the job that makes a release holds them.

1. **The database** is `/data/rusterisk.db`, with its rollback journal beside it, which is empty once
   the server has stopped. No release changes the journal mode. Where the database goes, its journal
   goes with it.
2. **While `/trial/trial` is there,** pages and API answer 503 for everything but `/healthz` and the
   server's own `calls`, commands that change something refuse, and the server never makes a new
   database. It cannot write in `/trial`. If that folder is missing, the same holds, and a server
   that meets an engine with a higher number then sends no site.
3. **`check-database before.new`** gets a bare name in `/data` and never a path. It checks that file,
   brings it up to date in place, reads all of it, and opens no other file in `/data`. The script
   deletes the file. The command fails after 2 minutes, because the health check gives a start 180 s,
   as long as the scripts wait.
4. **`calls`** ends with 0, 9, 10, 11 or 1, and waits as the contract says.
5. **If `/data/machine` is missing, the data waits.** `restored` refuses while `/trial/trial` is there.
   `restored` with the name of an account is in every release, because `back-server restore` ends with
   that command, and by then the *old* server runs.
6. **No release changes `totp-key` or another file beside the database during a trial,** because only
   the database goes back. A release that needs a new file there makes it once the trial is over,
   without a new start, or runs without it until then.
7. **These stay as they are:** the folders `/data`, `/trial`, `/run/rusterisk` and `/run/web` with
   `web.sock`, the users 10001, 10003 and 10004, and the health check of every image that has one.
   The scripts never change `compose.yaml`. A release that needs another one refuses to start without
   it and says so, and its `check-database` fails for that before anything has changed. It also fails
   if a setting is missing or not valid that the health check needs. Then a person first puts the new
   file in place, by the notes of that release.
8. **The first line of the front** gets a new form only when the server and the engine of the release
   before read that form too.
9. **An older release refuses a database with a migration that it does not know,** and changes
   nothing in it. It goes by nothing else. So a release that writes anything which an older one would
   misread or pass over brings a migration, also an empty one.
10. **The test** takes the last *published* image, with the scripts and the `compose.yaml` *as they
    were published with it*. It goes to the new image, back, and to the new one again. The scripts of
    the same commit would change together with the mistake.
11. **The server and the engine of two neighbouring releases work together,** both ways round,
    because the engine never goes back with the server. The test says so with one order that removes
    a phone.

**The engine** goes on in the folder of the one before it, whichever of the two is newer. `sites/`
has a folder for each format. `journal-id`, `registrations.json`, later `minutes.json`, and what
stands around each entry of the journal only ever get new fields, and an engine passes over those
that it does not know. An entry can have a form that is new as a whole. Whoever cannot read one
passes over it and goes on with the next. `devices.json` and `emergency.json` are the exceptions: an
engine refuses one with a field that it does not know. So after going back over a release that has
added one, no phone can sign in, or there is no small site for 000, until the server has sent its
site. The journal never goes back, so no number is given twice.
