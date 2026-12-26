# Installing Rusterisk on a new machine

**NOT FOR USE YET.** Nobody has gone through this guide on a real machine. The scripts and the
compose file that it uses have only run with stand-ins for the server and the engine. The compose
file opens no port for pages or for phones over the internet yet. The engine is on the network of
the machine itself and opens UDP 5060 and the ports for sound there. Who reaches those is decided
by the firewall of 3.3 and by `RUSTERISK_PLACE`. And no line to the outside has been tried with a
real phone provider yet, so take it that nobody can call 000 or any other emergency number with it.
Do not use it as the phone system of an office.

Rusterisk is a phone system for an office, written new in Rust, with a call engine of its own.
This guide leads from an empty machine in Google Cloud to a running installation, and then through
the work of every month. A machine that stands in the office itself differs in a few steps:
[part 11](#11-a-machine-in-an-office) names them, so read it first. What each part of the system
does is in [`docs/ARCHITECTURE.md`](../docs/ARCHITECTURE.md), and what it can do today is in "What
is there today" there.

## How to read it

- Every step says what to type, and then **Look:** what shows that it worked. Do not go on while a
  look shows something else.
- Type as root, after `sudo -i`. A command that begins with `./` or has `docker compose` in it is
  typed in `/etc/rusterisk`.
- Words in capitals stand for something of your own. `pbx.example.com`, `phones.pbx.example.com`
  and addresses that begin with `192.0.2.` or `198.51.100.` are examples.
- `deploy/` is the folder of that name in this repository. Step 4.4 fetches it to
  `/root/rusterisk`, and a command that names it is typed there.
- **Planned:** marks what is not built yet. Such a step says what you will need then, and is not
  done today. All of them are in [the last part](#14-what-comes-later).

## What you need before the first step

- A project in Google Cloud in which you may make a machine, a network, an address and firewall
  rules.
- The right to set records for two names in DNS: one for the pages, one for desk phones.
- A computer with a browser, `dig` and Google's program `gcloud`, and your own address if it is
  fixed.
- **Planned:** the digests of the four images and the commit that they were built from, read on
  the page of the release job.
- For each office: its public address on each of its ways to the internet, and whether they are
  fixed. For each line, what its provider has written: its server, the networks from which calls
  and sound come, how to sign in, how many calls it carries at once, and your numbers.
- A mailbox that somebody reads every day, for warnings, and a mail server that sends for you on
  a port that is not 25.
- A number outside that you may call as a test, such as your own mobile phone. Never 000.

## 1. What stands at the end

One machine with four containers. Each runs without root and sees only what it needs. `web` and
`phones` are called the fronts.

| Container | Does | When it stops |
|---|---|---|
| `engine` | Calls | No call, also not to 000 |
| `server` | Pages, accounts, the database, mail | Calls go on. Nobody can sign in or change anything |
| `web` | Encrypts the pages on port 443 and passes them to the server | Calls go on. Nobody reaches the pages |
| `phones` | Encrypts the connections of desk phones on port 5061 and passes them to the engine | Desk phones that come over the internet cannot call, also not 000 |

Where each of them keeps its files is in [part 13](#13-to-look-things-up).

## 2. The office, before any machine

These come first, because they are what people have when the system is down.

1. **A mobile phone for 000 in every office,** charged and within reach, and a sticker on every
   desk phone: "If 000 does not ring within 10 seconds, hang up and use the mobile."
2. **A battery for the router and the switch,** and a second way to the internet on the router,
   such as 4G. With the machine in a data centre, no desk phone works while the office has no
   internet, not between desks and not for 000. Ask the provider of the lines to divert the
   numbers when the system cannot be reached. The address of that second way counts for desk
   phones: [14.1](#141-when-a-release-opens-a-port).
3. **Visitors get a network whose address outside is not the office's, or none.** One address gets
   only a share of the places on 443 and 5061, and everybody in an office comes from one.
4. **A name for every handset and every socket,** written on it, so that a person on the phone
   can say which one it is.
5. **Only models of desk phones that somebody has tried with this system.** **Planned:** the list
   of them.
6. **A number outside is called once a month** from a desk phone of every office, such as your own
   mobile phone. Nobody dials 000 to try something.

**Look:** go to each office once and ask for the mobile phone. It is there, and it is charged.

## 3. The machine in Google Cloud

### 3.1 The machine

Make it in the console. This has to be so:

| | Choose |
|---|---|
| System | Debian 12 or newer, or Ubuntu 22.04 or newer |
| Size | 2 processors that are not shared, 4 GB of memory, 30 GB of disk, x86-64. Nobody has measured less |
| Network | A new one, for this machine alone, without the rules that Google offers for it. Leave the boxes for HTTP and HTTPS empty. Not the network `default`: its rules `default-allow-ssh`, `default-allow-rdp`, `default-allow-icmp` and `default-allow-internal` let in SSH from everywhere and everything from the other machines of the project |
| Network tag | `rusterisk` |
| Service account | None |
| Metadata and start script | Nothing secret: no password, no private key, no token. The public SSH keys that Google keeps there are fine |
| Disk | One. Nothing of its own for `/var/lib/rusterisk` or a folder below it |
| IPv6 | None |
| What else runs on it | Nothing. No website, no other container, no accounts of other people |

**Look:** the page of the machine in the console names the new network and the tag, and no service
account.

### 3.2 Its address

Reserve a public IPv4 address in the region of the machine and give it to the machine. A reserved
address stays when the machine is made anew from a snapshot, so phones and the provider find it
again without waiting.

**Look:** the console shows the address as `Static`, in use by this machine.

### 3.3 Google's firewall

One rule today, for incoming connections, with the tag of the machine as its target:

| Port | From | For |
|---|---|---|
| TCP 22 | `35.235.240.0/20`, from where Google's own SSH comes, and your address if it is fixed | You |

Everything else stays shut. **Make a rule only when the part behind it is there:** a port that is
open for nothing is open for whatever comes there later. **Never make a rule for UDP 5060:** desk
phones do not come over the internet on it. Do not install or switch on a firewall on the machine
itself, and never reload one there: Google's is the one.

**With the first line to a provider** two more are made, and not before. Each further line adds
the networks of its provider to both:

| Port | From | For |
|---|---|---|
| UDP 5062 to 5081, typed as `5062-5081` | The networks of the provider | Calls on lines |
| UDP 10000 to 10519, typed as `10000-10519` | The same | Their sound |

**Planned:** the rules for pages and desk phones. The notes of a release say when one is due, and
[14.1](#141-when-a-release-opens-a-port) has them.

**Look:** without a line, the list of firewall rules has one rule that lets something in to this
machine. It is for TCP 22, and it names Google's range and, if it is fixed, your address.

### 3.4 The two names

Two names, each with one `A` record that is the reserved address, and no `AAAA` record: one for the
pages, such as `pbx.example.com`, and one for desk phones, such as `phones.pbx.example.com`. Never
the same name for both. And one `CAA` record at the name of the pages:

    pbx.example.com.  CAA  0 issue "letsencrypt.org; validationmethods=tls-alpn-01"

Put it at the name of the pages and never at the domain itself: it holds for every name below the
one where it stands, and there it would stop the certificates of your website. If the name of the
desk phones does not end with the name of the pages, it gets the same record.

**Look,** from any computer:

    dig +short A pbx.example.com
    dig +short AAAA pbx.example.com
    dig +short CAA pbx.example.com

The first says the reserved address, the second nothing, the third the record above from its `0`
on. For the name of the desk phones, the first two.

**Planned:** a certificate for each name, see [14.2](#142-certificates).

### 3.5 Who can get in

Everybody with the right to change this project, its machines or its snapshots can read and change
everything on the machine. So keep that list short, and let each of these accounts have a second
factor. The same holds for the account at your DNS provider: whoever can change the two names can
get certificates for them.

Sign in with an SSH key, never with a password. At Google, take OS Login with a second factor, or
keys for this machine alone with "Block project-wide SSH keys" switched on. If your own address is
not fixed, connect through Google (IAP), with the role "IAP-secured Tunnel User", from your own
computer:

    gcloud compute ssh MACHINE --tunnel-through-iap

Nobody has tried that command with this guide yet. The SSH button of the console may come from
another address. **If it does not get through, leave the rule as it is, and never let everyone in
on 22,** whatever a page of Google proposes. Become root with `sudo -i`.

**Look,** on the machine:

    sshd -T | grep -E '^(passwordauthentication|kbdinteractiveauthentication|permitrootlogin|authenticationmethods) '
    grep PRETTY_NAME /etc/os-release
    findmnt --target /var/lib
    curl -s -H 'Metadata-Flavor: Google' http://169.254.169.254/computeMetadata/v1/instance/service-accounts/

The first shows `passwordauthentication no`, `permitrootlogin` with `no` or `without-password`,
and one of two pairs. With keys alone: `kbdinteractiveauthentication no` and
`authenticationmethods any`. With OS Login and a second factor: `kbdinteractiveauthentication yes`
and `authenticationmethods publickey,keyboard-interactive`, because Google asks for the second
factor that way, after the key. Leave that as it is. The second names the system. The third names
`/` as the place that `/var/lib` lies on. The fourth names no account. If it says
`command not found`, install `curl` first and type it again. If it names one, take the service
account away from the machine before you go on.

With keys alone, if the first shows something else, open a second window and see that your key
works. Then the two lines below. Never with OS Login and a second factor, or nobody gets in any
more.

    printf 'PasswordAuthentication no\nKbdInteractiveAuthentication no\nPermitRootLogin prohibit-password\n' > /etc/ssh/sshd_config.d/00-keys-only.conf
    sshd -t && systemctl reload ssh

Whichever way you took, sign in once more from a second window before you close the first one.

## 4. The system on the machine

### 4.1 Updates of the system

Security updates of the system come by themselves, and no update restarts the machine: that is
done once a month, see [8.5](#85-once-a-month). `tmux` is for later: the scripts are typed in it.
`git` fetches this repository.

    apt-get update && apt-get install unattended-upgrades tmux git

**Look:**

    apt-config dump | grep -E 'Periodic::Unattended-Upgrade |Automatic-Reboot '

It shows `APT::Periodic::Unattended-Upgrade "1";`, and no line that says `Automatic-Reboot "true";`.
If the first is missing: `dpkg-reconfigure --priority=low unattended-upgrades`, and answer yes.

### 4.2 The clock

**Look:**

    timedatectl show --property NTPSynchronized --value

It says `yes`. Right after a start that can take some minutes. If it stays `no`, `timedatectl`
says whether the NTP service is active. Put that right first: certificates and the codes for
signing in go by the clock.

### 4.3 Docker

Install Docker Engine and the Compose plugin from Docker's own package source, as
<https://docs.docker.com/engine/install/> says for your system, and not the packages of the
system. Do not follow its page "Post-installation steps": nobody is put into the group `docker`,
because whoever is in it is root. Then hold the packages, so that no update of Docker comes by
itself:

    apt-mark hold docker-ce docker-ce-cli containerd.io docker-compose-plugin

**Look:**

    docker version --format '{{.Server.Version}}'
    docker compose version --short
    apt-mark showhold
    getent group docker

The first says 28 or newer, the second 2.17.0 or newer (5 follows on 2), the third names the four
packages. The fourth ends with a colon, so nobody is in the group.

Held means that repairs do not come by themselves either: [8.5](#85-once-a-month).

### 4.4 The files of this repository

    git clone ADDRESS /root/rusterisk
    cd /root/rusterisk

ADDRESS is the address of this repository, which the button "Code" on its page shows.
**Planned:** the page of the release job names the commit that your images were built from, and
`git checkout COMMIT` takes it. Whatever names `deploy/` below is typed in `/root/rusterisk`.

**Look:**

    git rev-parse HEAD
    ls deploy/machine

The first says that commit, or today the newest one on the page of the repository. The second
names `daemon.json`, `machine-id`, `rusterisk-machine.service`, `rusterisk.conf` and `sysctl.conf`.

### 4.5 Containers that go on while Docker starts again

Before the first container exists:

    cd /root/rusterisk
    install -m 0644 deploy/machine/daemon.json /etc/docker/daemon.json
    systemctl restart docker

If `/etc/docker/daemon.json` is there already, leave out the `install`: add `"live-restore": true`
to that file by hand, with a comma between the lines.

**Look:**

    docker info --format '{{.LiveRestoreEnabled}}'

It says `true`. Never change this file again while containers run.

### 4.6 The folders, and the files of the keys

    cd /root/rusterisk
    install -m 0644 deploy/machine/rusterisk.conf /etc/tmpfiles.d/rusterisk.conf
    systemd-tmpfiles --create /etc/tmpfiles.d/rusterisk.conf

At every start of the machine, systemd makes them again if one is missing, and puts owners and
modes right. Nobody makes one of them by hand.

**Look:**

    (cd /var/lib/rusterisk && stat -c '%a %u %g %n' /etc/rusterisk . trial copies server engine voicemail tls tls/phones tls/web certificates certificates-state /etc/rusterisk/*)

    700 0 0 /etc/rusterisk
    700 0 0 .
    755 0 0 trial
    700 0 0 copies
    700 10001 10001 server
    700 10002 10002 engine
    2750 10002 10001 voicemail
    755 0 0 tls
    2750 10005 10004 tls/phones
    2750 10005 10003 tls/web
    700 10005 10005 certificates
    755 10005 10005 certificates-state
    400 10001 10001 /etc/rusterisk/apns-key.p8
    400 10001 10001 /etc/rusterisk/fcm-key.json
    400 10001 10001 /etc/rusterisk/smtp-ca.pem
    400 10001 10001 /etc/rusterisk/smtp-password

The numbers are the users that the containers run as. The four files are the keys of the server.
They are empty until one is used. No user of the machine may have one of these numbers:

    getent passwd 10001 10002 10003 10004 10005

It says nothing.

### 4.7 The ID of the machine

The server knows by it when its data has come from another machine.

    cd /root/rusterisk
    install -m 0700 deploy/machine/machine-id /etc/rusterisk/machine-id
    install -m 0644 deploy/machine/rusterisk-machine.service /etc/systemd/system/rusterisk-machine.service
    systemctl daemon-reload
    systemctl enable --now rusterisk-machine.service

**Look:**

    systemctl is-active rusterisk-machine.service
    cat /run/rusterisk/machine

The first says `active`. The second shows one line of letters, digits and hyphens, and not
`none`. Nobody ever writes or copies that file by hand.

### 4.8 A setting for the engine

So that the engine gets the buffer for sending that it asks for:

    cd /root/rusterisk
    install -m 0644 deploy/machine/sysctl.conf /etc/sysctl.d/rusterisk.conf
    sysctl -p /etc/sysctl.d/rusterisk.conf

**Look:**

    sysctl net.core.wmem_max

It says `net.core.wmem_max = 1048576`.

## 5. The files of the installation

### 5.1 Into `/etc/rusterisk`

    cd /root/rusterisk
    install -m 0600 deploy/compose.yaml /etc/rusterisk/compose.yaml
    install -m 0700 deploy/update-server deploy/back-server deploy/replace /etc/rusterisk/

Only the first time, because it would empty a `.env` that is filled:

    install -m 0600 deploy/example.env /etc/rusterisk/.env

**Look:**

    ls /etc/rusterisk

It shows `.env` only with `ls -a`, and otherwise `apns-key.p8`, `back-server`, `compose.yaml`,
`fcm-key.json`, `machine-id`, `replace`, `smtp-ca.pem`, `smtp-password` and `update-server`.
Nothing else belongs in this folder, and nobody changes `compose.yaml`.

### 5.2 `.env`, line by line

Open `/etc/rusterisk/.env`. A line without a value counts as not set, and most stay so. What to
write, in the order of the file:

| Line | Write |
|---|---|
| `COMPOSE_FILE` | Leave it as it is |
| `ENGINE_IMAGE`, `PHONES_IMAGE`, `WEB_IMAGE`, `SERVER_IMAGE` | For each a name with its digest, `NAME@sha256:...`, without a tag and without a port, or the scripts refuse it later. **Planned:** you read them on the page of the release job, and never take one from a mail. After the first start only the scripts change these lines |
| `RUSTERISK_PLACE` | `cloud` |
| `RUSTERISK_LOCAL_NETS` | Nothing. Only if desk phones reach this machine through a VPN that ends on it: the network of that VPN, such as `10.8.0.0/24`, and what [part 13](#13-to-look-things-up) says about it. Never a network inside `198.18.0.0/15` |
| `RUSTERISK_EXTERNAL_ADDRESS` | The address of 3.2, which the console shows as `Static`. The providers of lines send calls and sound there |
| `RUSTERISK_MOST_MINUTES_A_DAY` | The most minutes of calls to the outside in 24 hours, such as `3000`. Nobody can raise it on the pages. Without it no line can be added there |
| `RUSTERISK_MOST_OVERSEAS_MINUTES_A_DAY` | Nothing. **Planned:** how many of those minutes can go overseas, if anybody calls there |
| `RUSTERISK_NAME` | The name of the pages: `pbx.example.com` |
| `RUSTERISK_URL` | `https://pbx.example.com` |
| `RUSTERISK_WS_URL` | `wss://pbx.example.com/ws` |
| `RUSTERISK_PHONES_NAME` | Nothing. **Planned:** the name of the desk phones, once they come over 5061 |
| `RUSTERISK_TIMEZONE` | The time zone of the offices, such as `Australia/Brisbane` |
| `RUSTERISK_WARNING_MAIL` | The mailbox that somebody reads every day. Without it nothing tells you that something is wrong |
| `RUSTERISK_MAIL_FROM` | The address that mail comes from |
| `RUSTERISK_SMTP_SERVER` | The mail server and its port, such as `mail.example.com:587`. Never port 25, which Google blocks |
| `RUSTERISK_SMTP_TLS` | Nothing. Only if the port is 465: `tls` |
| `RUSTERISK_SMTP_USER` | The name to sign in there with |
| `RUSTERISK_SMTP_PASSWORD_FILE` | `/run/secrets/smtp-password`, exactly so: it is the place in the container. Then fill that key, see 5.3 |

Every other line stays empty until you need it. `docs/ARCHITECTURE.md` says what each one means.

**Look:**

    grep '^[A-Z_]*=.' /etc/rusterisk/.env

It shows 17 lines. Compare each with the table. It is 18 with port 465, and 15 if your mail server
asks for no name and no password. Until the release job is there, the four images are missing,
and it is 13.

### 5.3 Filling a key

A key is one of the four files of 4.6. A password is typed so that it shows nowhere:

    ( IFS= read -rsp 'The password, then Enter: ' key && printf '%s\n' "$key" > /etc/rusterisk/smtp-password )

A key of several lines is copied into its file: `cat THE_FILE > /etc/rusterisk/apns-key.p8`. Then
delete the file that you copied from, on this machine and on your own. Written like this, a key
keeps its owner and its mode. Do not open one in an editor. A key counts only when its line in
`.env` names it. [8.4](#84-a-key) says how one is changed or taken away.

**Look:**

    stat -c '%a %u %g %s' /etc/rusterisk/smtp-password

It says `400 10001 10001` and a size that is one more than the password has characters.

### 5.4 Three looks before the first start

**Each bridge has a fixed network that no phone is on.** So nothing else on this machine may use
`198.18.0.0/15`:

    ip route get 198.18.0.1
    ip route get 192.0.2.1
    docker network ls

**Look:** the first two name the same way out, the same `via` and the same `dev`. The third shows
`bridge`, `host` and `none`, and nothing else.

Then let Docker read the two files:

    (cd /etc/rusterisk && docker compose config --quiet)

**Look:** it says nothing. If it names a line, put that line right. Until the release job is
there, it says that a service has neither an image nor a build context, and nothing else. If it
shows a line of `.env`, look for a password in what it printed before you send that to anybody.
Without `--quiet` it prints every setting, with names and mail addresses: never send that on as
it is.

Start nothing yet. The first start has an order of its own, in [part 6](#6-the-first-start).

## 6. The first start

**Planned:** the images. Until the release job is there, this part cannot be done.

One service at a time, in this order, each under the lock of the scripts. Nobody starts a service
without `--no-deps`, its name and that lock.

    cd /etc/rusterisk
    flock /etc/rusterisk docker compose up -d --no-deps engine
    flock /etc/rusterisk docker compose up -d --no-deps server

**Look,** after each. The server can take 3 minutes:

    docker compose ps

The line of each service that was started says `(healthy)`. If one does not get there:
`docker compose logs engine`, or `server`. `RUSTERISK_START_EMPTY` stays empty: a first start does
not need it.

**Planned:** `web` is started in the same way once its certificate is there, and `phones` once
its name is in `.env` as well.

**After every start of the machine** Docker starts again what ran before. **Planned:** a unit
that starts an engine or a front that did not run when the machine went down. Until then, type
that `docker compose ps` after every start of the machine. One that is missing from its list does
not run: [part 9](#9-when-something-is-wrong).

## 7. Is it right

    docker compose exec server rusterisk-server calls; echo "ended with $?"

| Ends with | Means | Do |
|---|---|---|
| 0 | The engine has the site of this server, and no call to 000 is up | Nothing |
| 9 | The same, and a call to 000 is up | Nothing, and replace nothing now |
| 11 | The engine does not have the site of this server | `docker compose logs server` says why |
| 10 | The same, and a call to 000 is up | The same, once that call is over |
| 1 | Nobody knows, because no engine or no server answers | `docker compose ps`, then [part 9](#9-when-something-is-wrong) |

**Look:** it ends with 0, and says when the last call to 000 was.

**Planned:** the pages. What to look at once they are open, from the first account to the watch
from outside, is in [14.3](#143-when-the-pages-are-open).

## 8. Every day and every month

### 8.1 Typing a script

- **Inside `tmux`:** `tmux new -s work`. If the connection to the machine breaks, the script goes
  on, and `tmux attach -t work` shows what it said.
- **One at a time.** A second one says so and ends. `lslocks` names the program that holds
  `/etc/rusterisk`.
- **A script that stops says `STOPPED`, and its last line says what to type.** Type that, at once,
  and nothing else: after a stop in the middle of `./replace` there may be no engine.
- **An image is a name with its digest.** **Planned:** you read it on the page of the release job,
  and never take one from a mail.

### 8.2 A new server

Before it, run `calls` as in part 7. If it does not end with 0, put that right first. Write down
when the last call to 000 was. Then:

    ./update-server NAME@sha256:...

**Look:** its last lines begin with `ON TRIAL, the pages are shut.` Calls and phones go on. Nobody
can change anything until you have said which it is:

| | Type |
|---|---|
| Good | `rm /var/lib/rusterisk/trial/trial && sync`. Then sign in and look at the phones and messages |
| Not good | `./back-server` |
| Not good, after that `rm` | `./back-server restore`, within a week and before the next update. Then the pages wait: [part 10](#10-data-that-comes-back) |

**Look,** after going back: `THE OLD SERVER RUNS, with the data from before the update.`

- Never move or rename `trial` to have a look.
- A phone that was stolen can only be removed on the pages. So whoever hears of one during a trial
  ends the trial first.
- Going back loses the record of calls from the trial, also of those to 000. Links in mails from
  that time never work, and voicemail of the last 3 days that nobody has heard is mailed again.

### 8.3 A new engine, `phones` or `web`

    ./replace engine NAME@sha256:...

It names the command for going back, says what it cuts, and asks for a `yes`. It refuses while a
call to 000 is up.

| Service | Cuts | So type it |
|---|---|---|
| `engine` | Every call that is up | When nobody is on a call, and not within an hour after a call to 000 |
| `phones` | The connection of every desk phone. They connect again by themselves | When nobody dials or rings, and not within an hour after a call to 000 |
| `web` | Every page that is open | At any time |

**Look:** its last line says what to try, such as `Let two phones call each other.` Do that. If
they do not hear each other, type the command for going back.

If it said `Nobody knows whether there are calls` before its question, or
`The engine does not have the site of this server`, run `calls` afterwards. 0 or 9: all is well.
11: look at `docker compose logs engine`, and go back.

### 8.4 A key

Fill the file as in 5.3. The server reads its keys only at its start:

    flock /etc/rusterisk docker compose restart --no-deps -t 30 server

If its line in `.env` is new or changed as well, the container is made anew in its place:

    flock /etc/rusterisk docker compose up -d --no-deps -t 30 server

**Look:** `docker compose ps server` says `(healthy)`, and `calls` ends with 0. Not during a trial.

**A key that is no longer used:** empty its line in `.env`, empty the file as well
(`: > /etc/rusterisk/smtp-password`), and make the server anew as above. In that order: a line
that names an empty file stops all mail, warnings as well. With the password of the mail server
goes the line `RUSTERISK_SMTP_USER`, because one without the other stops all mail too.

**Planned:** when `phones` is no longer used, its name goes out of `.env`, and the server is made
anew once, in the same way.

### 8.5 Once a month

1. **The number outside,** from a desk phone of every office, as part 2 says.
2. **Docker.** Held means that repairs do not come by themselves, also not those that keep a
   container in its container. Let Docker's list of security advisories send you a mail, and look
   whether one of its four packages has a new release:

       apt-get update && apt list --upgradable 2> /dev/null | grep -E 'docker|containerd'

   One that repairs security is installed within a week, when no call is up, not within an hour
   after a call to 000, and not during a trial:

       apt-mark unhold docker-ce docker-ce-cli containerd.io docker-compose-plugin
       apt-get install docker-ce docker-ce-cli containerd.io docker-compose-plugin
       apt-mark hold docker-ce docker-ce-cli containerd.io docker-compose-plugin

   **Look:** the looks of 4.3 and 4.5 again, `docker compose ps` says `(healthy)` for every
   service, and `calls` ends with 0. If it ends with 1: the row "Docker was stopped" in part 9.
3. **The kernel.** If `/var/run/reboot-required` is there, restart the machine at such a time as
   well: `calls` says whether a call is up. **Look:** `docker compose ps` afterwards, as in part 6.
4. **Rusterisk itself.** **Planned:** the page of this repository sends you a mail about each
   release, and its notes say what it repairs. One that repairs security is installed within a
   week, as 8.2 and 8.3 say. If its notes name a file of `deploy/`, take that commit as in 4.4,
   install that one file as in 4.5 to 4.8 or 5.1, never `.env`, and make anew the service that the
   notes name. `daemon.json` changes only while no container runs, as 4.5 says. An engine that
   runs asks for the buffer only at its start. So after 4.8 on a machine in use, make it anew,
   when nobody is on a call and not within an hour after a call to 000:

       flock /etc/rusterisk docker compose up -d --no-deps --force-recreate engine

   Then `calls` ends with 0. Until there are releases, nothing tells you of a repair.
5. **Who can get in.** The list of 3.5, and the rules of 3.3. In an office, that is
   `~/.ssh/authorized_keys` of each user of the machine, and what the router forwards. **Look:**
   both are as you left them, and nobody is on the list who has left.
6. **Planned:** a restore, tried on a new machine.

### 8.6 When a person leaves

On the same day: their account in the project at Google, their SSH key, their account in
Rusterisk, and their account at the DNS provider. Also their desk phone and their apps, and their
address wherever warnings go: `RUSTERISK_WARNING_MAIL`, Docker's mails, the watch from outside.
Whoever was on the list of 3.5 could read all four keys of 5.3, so each of them gets a new value
where it was made, and then here (8.4).

**Look:** none of these names them any more.

## 9. When something is wrong

**Never type a command that stands in a log,** and never send a log to anybody before you have
looked for names, numbers and addresses in it.

| You see | Do |
|---|---|
| A script said `STOPPED` | What its last line says, at once |
| A script says that another one runs | Wait for it. `lslocks` names it. If its window is gone, the lock ends within 3 minutes as a rule |
| The power went, or the machine started, in the middle of `./update-server` | If `/var/lib/rusterisk/trial/trial` is there: `./back-server`. If not: `flock /etc/rusterisk docker compose restart --no-deps -t 30 server`, and begin again |
| The same in `./back-server` | The same command again |
| The same in `./replace` | The same command again, or the one that it printed for going back. At once: there may be no engine |
| `docker compose ps` shows no engine | `./replace engine IMAGE`, with the image that `ENGINE_IMAGE` names in `.env`. It says that nothing of the engine runs, so its question takes a `yes` at once. Until then no phone of this system can call 000. The same for a front that is missing |
| `docker compose ps` shows no server, and none of the rows above is yours | `flock /etc/rusterisk docker compose up -d --no-deps server`. If it comes again, or says `(unhealthy)`: `docker compose logs server`. Calls go on meanwhile |
| Docker was stopped, or updated | Run `calls`. 0 or 9: nothing. 1, and nobody is on a call: `flock /etc/rusterisk docker compose up -d --no-deps --force-recreate engine` |
| The pages say `update_on_trial` | A trial is on: 8.2 |
| The pages say `data_waits` | [Part 10](#10-data-that-comes-back). The log of the server and a mail say why |
| The status says `other_database` | The server has another database than the one that the engine knows. Put the right one back from a backup, as part 10 says. Only the server stops for that, so no call ends. Without a backup, see below |
| All phones of one office are gone at once | Its public address has changed. Put the new one into the rules for 5061 and for sound, or the phones come back without any sound. Or open both to everyone: "About 5061" in [14.1](#141-when-a-release-opens-a-port) |
| Many strangers on 5061 | Restrict its rule to the offices, as "About 5061" says |
| A desk phone, a mobile phone with the app or a computer was stolen | Remove it on the pages at once. During a trial, end the trial first. If your SSH key was on it: 3.5 |

**Without a backup for `other_database`.** Every phone that only the engine knew is gone after
this, and has to be added again with a new password. Write `RUSTERISK_START_EMPTY=yes` into
`.env`, and make the server anew. Wait until `calls` ends with 0. Then empty that line, and make
it anew a second time, because the setting must not stay:

    flock /etc/rusterisk docker compose up -d --no-deps -t 30 server

**Look:** `grep -c '^RUSTERISK_START_EMPTY=$' /etc/rusterisk/.env` says 1, and `calls` ends with
0.

**After a break-in,** first put in a release without that fault, with `./update-server` or
`./replace`: what is made new while somebody can still get in is read again. Then make new
whatever that part could read. **Planned:** how a certificate is made new.

| Somebody was in | New |
|---|---|
| `engine` | A new name and password for every desk phone. New passwords for the lines, at the provider, and then on the page of each line |
| `web` | The key and the certificate of the pages |
| `phones` | The key and the certificate of its name, and a new name and password for every desk phone |
| `server` | All four keys of 5.3. Then `restored`, as in part 10, which takes every app, session, link and code and the password of every account. Then a new name and password for every desk phone |
| The machine | A new machine with the data of a snapshot from before, as part 10 says, and then all of the rows above, and every SSH key that was on it. Switch the old one off, and keep its disk until somebody has looked at it |

**Planned:** a desk phone that does not connect. What the log of `phones` says about it is in
[14.4](#144-a-desk-phone-that-does-not-connect).

## 10. Data that comes back

An older copy of the data brings back what was removed since: phones, accounts, passwords. So the
pages stay shut until a person on the machine has said which of them are gone. Desk phones work at
once, and so do calls to the outside and to 000. But no line signs in on the new machine, because
two with the same line take each other's calls. Once the old one is off for good, write what
`/run/rusterisk/machine` says on the new one behind `RUSTERISK_MACHINE=` in `.env`, and make the
engine anew while nobody talks.

1. **Always a new machine from the snapshot,** made with the whole table of 3.1: its network, its
   tag, no service account. Stop the old one first, and move the reserved address. Never put the
   disk of a snapshot into the old machine. Once the new one is right, delete the old one with
   its disk. **Look:** all looks of 3.1 and 3.5,
   `cat /run/rusterisk/machine /var/lib/rusterisk/server/machine` on the new machine shows two
   IDs that differ, its own and that of the machine that the data comes from, and the pages say
   `data_waits`. If the ID is the same, nothing has noticed the copy: step 2 counts for you as
   well. **Only to try a restore,** leave the old machine running, with its address and its disk,
   and delete the new one afterwards. After a break-in, keep the old disk, as part 9 says.
2. **Whoever puts back the database or the folder `server` by hand,** also on the same machine,
   types `rm /var/lib/rusterisk/server/machine` first, before any server starts or is updated.
3. **On the same day,** once `calls` has ended with 0 or 9:

       docker compose exec server rusterisk-server restored ACCOUNT

   It shows all desk phones and all mail addresses, asks which are gone, and goes on after a
   `yes`. Then it prints a setup code for that account. Every other account gets one with
   `docker compose exec server rusterisk-server reset-account NAME`, and every app is paired
   again.
4. **Still on the same day, the rest of that disk.** It has the SSH keys, the keys of 5.3, the
   images in `.env`, Docker and the system of that day as well. Take out the SSH keys of everybody
   who has left, fill in again each key that has changed since (8.4), bring back the images that
   ran last (8.2, 8.3), and go through 8.5. The same counts in an office, where a backup is put
   onto a new machine.

**Look:** the pages open, and `calls` ends with 0.

- Nobody ever writes or copies the ID of a machine by hand, in either place.
- If the log says that the ID of this machine could not be read, repair 4.7. Do not run `restored`
  for that.
- On a machine that shows `none` (part 11) nothing notices a copy. Run `restored` after every
  restore.

## 11. A machine in an office

The same guide, with these differences:

| Step | In an office |
|---|---|
| 2 | The machine hangs on the battery of the router and the switch as well. The network for visitors has no way to this machine. The machine stands where only few people can get at it, because whoever takes its disk has every key and all data |
| 3.1 | Any machine of that size with Debian 12 or newer, or Ubuntu 22.04 or newer, and one disk. What is said about a network, a tag, a service account and metadata has no meaning there |
| 3.2, 3.4 | The names point to the public address of the office, which has to be a fixed one. The router has to lead the names back to the machine for people in the office as well |
| 3.3 | There is no firewall of Google, and today the router forwards nothing to the machine, unless a provider sends calls to your address without a sign-in from here: then it forwards UDP 5062 to 5081 and UDP 10000 to 10519, from the networks of that provider only. **Planned:** it forwards TCP 443 and UDP 3478, and only TCP 443, for the certificates, if no app is used outside the office, or none at all then if the certificates are your own. For desk phones outside it forwards TCP 5061 and UDP 10000 to 10519 as well. The router forwards nothing else to it, and above all never UDP 5060 and never TCP 22: desk phones do not come over the internet on 5060. If the office has IPv6, the router lets nothing in to this machine that way. A router or firewall of the office must never drop anything on 5061 without a word: it refuses, so that a phone knows at once that its connection is dead. **Look:** the page of the router lists the ports of this row and no other |
| 3.5 | The step about SSH counts here as well, and more: a new Debian lets people in with a password. The `gcloud` command and the fourth look are only for Google |
| 4.7 | A machine without an ID in its firmware shows `none`, and so does one whose ID is nothing but `0` and `F`, which is printed on more than one machine of its kind. Then nothing notices data that has come from another machine, and after a restore a person runs `restored` by hand: [part 10](#10-data-that-comes-back) |
| 5.2 | `RUSTERISK_PLACE` is `office`. `RUSTERISK_LOCAL_NETS` names the networks that desk phones are on, such as `192.168.20.0/24`. If it stays empty, every private network counts as one. A phone in a network that is not named gets no answer. `RUSTERISK_EXTERNAL_ADDRESS` is the public address of the office |

## 12. Never

- Dial 000 to try something.
- Make a rule for UDP 5060, or one for a part that is not there yet.
- Put the `CAA` record at the domain itself.
- Put anybody into the group `docker`.
- Start a service without `--no-deps`, its name and the lock.
- Type a script outside `tmux`, or two at once.
- Replace the engine or `phones` within an hour after a call to 000.
- Move or rename `trial`.
- Take a digest from a mail.
- Type a command that stands in a log, or send a log on unread.
- Write or copy the ID of a machine by hand.
- Send a setup code or the admin token to anybody, or type the token into a browser.
- Change `compose.yaml`, or `daemon.json` while containers run.
- Switch on a firewall on the machine, or use `198.18.0.0/15` for anything.
- Put the disk of a snapshot into the old machine.
- Leave `RUSTERISK_START_EMPTY` set after its one start.

## 13. To look things up

| On the machine | Holds |
|---|---|
| `/etc/rusterisk` | The compose file, `.env` with what differs between machines, the three scripts for updates, the keys. Only root |
| `/var/lib/rusterisk` | All data: the database in `server`, what the engine keeps in `engine`, what callers leave in `voicemail`, certificates in `tls`. Only root can enter it. One disk, with nothing mounted below it |
| `/run/rusterisk` | The ID of this machine, written new at every start |

| | Where |
|---|---|
| Folders, files, owners and modes | 4.6 |
| Ports | 3.3, and 14.1 for those that come later |
| The lines of `.env` | 5.2, and "Network and settings" in [the contract](../docs/ARCHITECTURE.md) |
| What `calls` and the other commands of the server say | Part 7, and "Commands of the server" there |
| How many phones, calls and connections there is room for | "Limits" there |
| What the scripts do, and how they are tried | [`README.md`](README.md) beside this file |

**A VPN that ends on this machine** has a port of its own, which needs a rule in 3.3. If it needs
masquerading on this machine, that rule names the network of the VPN as its source, such as
`-s 10.8.0.0/24`, and never everything that leaves by a card.

## 14. What comes later

Nothing in this part is done today. **Planned:** marks where the parts above come near it:

| Not built yet | Named in |
|---|---|
| A release job that publishes the images, and whose page names their digests and their commit | 4.4, 5.2, 6, 8.1, 8.5 |
| Calls overseas, calls in apps and browsers | 5.2, 11 |
| The lines for 443 and 5061 in the compose file. Until then nothing answers on these two | 3.3, 7, 11 |
| The front for desk phones on 5061, with its name | 3.3, 5.2, 6, 8.4, 9, 11 |
| Certificates, from a program of ours or by hand | 3.4, 6, 9 |
| A list of the models of desk phones that somebody has tried | 2 |
| A unit that starts what is missing after a start of the machine | 6 |
| A check from outside, and backups with a restore that somebody has tried | 7, 8.5 |

### 14.1 When a release opens a port

One rule for each row, made as the one in 3.3, and only when the notes of a release say that the
part behind it is there.

| Port | From | For |
|---|---|---|
| TCP 443 | Everyone | Pages, apps and browsers |
| UDP 3478 | Everyone | The sound of apps and browsers |
| TCP 5061 | The offices, if all their addresses are fixed, see below. Otherwise everyone | Desk phones |
| UDP 10000 to 10519 | Whoever may reach 5061, besides the providers of 3.3 | Sound |

Everyone is `0.0.0.0/0`, and a range is typed as `10000-10519`.

**About 5061.** Google's firewall drops what it does not allow, without a word. So a phone whose
address is no longer allowed shows for minutes that it tries, and no log of ours names it. If a
whole office loses its phones at once, look first whether its public address has changed. The new
address goes into the rule for 5061 and into the rule for sound, or the phones come back without
any sound. Restrict 5061 to the offices only if every way out of an office has a fixed address,
also the second one of part 2, and name them all in the rule. Otherwise leave it open to everyone.

### 14.2 Certificates

You will need one for each name, as files in `/var/lib/rusterisk/tls/web` and
`/var/lib/rusterisk/tls/phones`, and for desk phones a file with the roots that they know. A
program of ours will order and renew them.

### 14.3 When the pages are open

This needs port 443 and a certificate. It is written as it will be.

- **The admin token** is for a command on this machine, before the first account exists. Never
  type it into a browser, and never onto a command line, where other users and the history can
  read it. It goes through a pipe:

      printf 'Authorization: Bearer %s\n' "$(cat /var/lib/rusterisk/server/admin-token)" |
        curl --resolve pbx.example.com:443:127.0.0.1 -H @- https://pbx.example.com/api/v1/status

  **Look:** the answer has `"engine":"connected"`. If `curl` says something about the certificate,
  stop. Never add `-k`.
- **The first account.** The pages show the setup page while there is no account. It asks for a
  code that only the machine has: `cat /var/lib/rusterisk/server/setup-code`. **Look:** you are
  signed in, and that file is gone.
- **Two phones.** Add two extensions with a desk phone each, and let them call each other.
  **Look:** they hear each other, both ways.
- **Mail.** Give an extension your own mail address on the pages, and send it a test mail there.
  Then once with the address for the warnings. **Look:** both arrive. No look before this one
  shows whether mail works.
- **The watch from outside,** because everything of ours that warns runs on the machine that it
  warns about. A check at Google for HTTPS on `/healthz` of the name of the pages. It looks for
  `ok` and not at the certificate, and tells two people after 5 minutes without it: you, and
  somebody in the office. A second check that 5061 takes a connection. **Look:** both of you have
  had a warning from each, once, before anybody relies on it.
- **Backups.** A snapshot of the disk at Google every day. It holds every key and all data, so
  the list of who may read snapshots is as short as that of 3.5. A copy of `/etc/rusterisk` counts
  as much as the machine. A backup counts once it has been restored: one restore is done for real
  onto a new machine, as [part 10](#10-data-that-comes-back) says, before anybody relies on it.

### 14.4 A desk phone that does not connect

`docker compose logs --since 10m phones` has one line for each connection, and its last word says
how it ended. Do not try from the machine itself: nothing that comes from there is passed on.

| Word | Means | Do |
|---|---|---|
| `wrong_name` | The phone asked for another name than ours | The name of 3.4 in the phone, never the address |
| `refused_us` | The phone did not take our certificate | Its clock, and the roots that it knows |
| `nothing_in_common` | No version of TLS that both sides have | TLS 1.2 or 1.3 in the phone, or newer firmware |
| `not_tls` | What came was not TLS | Switch TLS on in the phone |
| `too_slow` | The handshake took too long, or the phone did not take what was sent | The line of that office |
| `too_many`, `pushed_out` | More connections than there are places | Visitors off the address of the office: part 2 |
| `engine_away` | The engine did not take the connection | `docker compose ps` |
| `closed`, `silent` | It ended as connections end, or nothing passed for too long | Nothing |
| `fault` | Something of ours is wrong | Send that line to whoever maintains the system |

### 14.5 Another system whose pages are phones

This is for a platform with users of its own, whose people call in its pages with a headset. It
needs everything of 14.1 to 14.3, with `RUSTERISK_WS_URL` in `.env`, and it is written as it will
be. What the other system has to build is in `browser/README.md` of this repository.

- **Where its pages are from.** On the page "Other systems", add the address of its pages as a
  browser writes it: `https://`, the name, and the port if it is not 443. Only pages from an
  address in that list can be phones.
- **A connection.** On the same page, add a connection: a name, the extension numbers that the
  other system can give out, and the networks that the requests of its server come from. Take a
  range that no desk phone has and none will get. Without networks its secret works from
  everywhere, so name them whenever its server has fixed addresses.
- **The secret** is shown once. It goes to whoever runs the other system, by a way that only they
  can read, and there into the place where that system keeps its secrets. Never into a mail, a
  chat, a ticket or a repository. Only its server ever holds it: no page and no app.
  **Look:** from the server of the other system, with the secret in a file that only it can read:

      printf 'Authorization: Bearer %s\n' "$(cat secret)" |
        curl -H @- https://pbx.example.com/api/v1/extensions

  The answer is `[]`. With `401`, the request came from a network that the connection does not
  name, or the secret is not the one that was shown.
- **Its people.** The other system adds an extension for each of them and lets them call with a
  page, both through the API. It can also get an extension that is there already: on the page of
  that extension, "Hand it over to another system". That asks for your password and a code,
  because the other system can let its person call from then on.
  **Look:** two of its people call each other, and each hears the other.
- **A phone that says that the network lets no sound through.** The rule for UDP 3478 of 14.1 is
  missing, or the network of that person lets no UDP out. Try the same page from another
  network before you change anything here.
- **A secret that somebody else may have seen.** "New secret" on the page, with the mark that it
  was stolen. The old one stops at once, and every page of its people has to come again. Without
  that mark the old one works for a day more, which is for changing it without a break.
- **When the other system goes.** Remove its connection. Its secret stops, the pages of its
  people are phones no more, and their extensions stay, with their desk phones, and belong to
  nobody.

`docker compose logs --since 10m web` has one line for each connection, and its last word says how
it ended. For a page that wanted to be a phone, the words of 14.4 hold, and these two:

| Word | Means | Do |
|---|---|---|
| `turned_away` | The page had no ticket that counts, came from an address that is not in the list, or there were too many | The address of its pages in the list above, and the clock of the other system's server: a ticket lasts a minute |
| `engine_away` | The engine could not be asked | `docker compose ps` |
| `server_away` | It was no phone but a visitor of the pages, and the server did not take the connection | `docker compose ps` |
