# Installing Rusterisk on a new machine

**NOT FOR USE YET.** Nobody has gone through this guide on a real machine. The scripts and the
compose file that it uses have only run with stand-ins for the server and the engine. The compose
file opens no port for pages or for phones over the internet yet. The engine is on the network of
the machine itself and opens UDP 5060 and the ports for sound there. Who reaches those is decided
by the firewall of 3.3 and by `RUSTERISK_PLACE`. And Rusterisk has no line to the outside yet, so
nobody can call 000 or any other emergency number with it. Do not use it as the phone system of an
office.

Rusterisk is a phone system for an office, written new in Rust, with a call engine of its own.
This guide leads from an empty machine in Google Cloud to a running installation, and then through
the work of every month. A machine that stands in the office itself differs in a few steps:
[part 6](#6-a-machine-in-an-office) names them. What each part of the system does is in
[`docs/ARCHITECTURE.md`](../docs/ARCHITECTURE.md), and what it can do today is in "What is there
today" there.

## How to read it

- Every step says what to type, and then **Look:** what shows that it worked. Do not go on while a
  look shows something else.
- Type as root, after `sudo -i`. A command that begins with `./` is typed in `/etc/rusterisk`.
- Words in capitals stand for something of your own. `pbx.example.com`, `phones.pbx.example.com`
  and addresses that begin with `192.0.2.` or `198.51.100.` are examples.
- `deploy/` is the folder of that name in this repository. Step 4.4 fetches it to
  `/root/rusterisk`, and a command that names it is typed there.

## Planned

**Planned:** marks what is not built yet. Such a step says what you will need then, and is not
done today. All of them:

| | Where |
|---|---|
| A release job that publishes the images, and whose page names their digests and their commit | 4.4, 5.2, 9.1 |
| Lines to a provider, calls in apps and browsers, voicemail | 1, 2, 3.3 |
| The lines for 443 and 5061 in the compose file. Until then nothing answers on these two | 3.3, 6, 8 |
| The front for desk phones on 5061, with its name | 3.3, 5.2, 6, 7, 9.4, 10 |
| Certificates, from a program of ours or by hand | 3.4, 7, 10 |
| A list of the models of desk phones that somebody has tried | 2 |
| A unit that starts what is missing after a start of the machine | 7 |
| A check from outside, and backups with a restore that somebody has tried | 8, 9.5 |

## What you need before the first step

- A project in Google Cloud in which you may make a machine, a network, an address and firewall
  rules.
- The right to set records for two names in DNS: one for the pages, one for desk phones.
- A computer with a browser and `dig`, and your own address if it is fixed.
- **Planned:** the digests of the four images and the commit that they were built from, read on
  the page of the release job.
- For each office: its public address on each of its ways to the internet, and whether they are
  fixed. **Planned:** the networks of the provider of each line.
- A mailbox that somebody reads every day, for warnings, and a mail server that sends for you on
  a port that is not 25.
- A number outside that you may call as a test, such as your own mobile phone. Never 000.
  **Planned,** until there is a line.

## 1. What stands at the end

One machine with four containers. Each runs without root and sees only what it needs. `web` and
`phones` are called the fronts.

| Container | Does | When it stops |
|---|---|---|
| `engine` | Calls | No call, also not to 000 |
| `server` | Pages, accounts, the database, mail | Calls go on. Nobody can sign in or change anything |
| `web` | Encrypts the pages on port 443 and passes them to the server | Calls go on. Nobody reaches the pages |
| `phones` | Encrypts the connections of desk phones on port 5061 and passes them to the engine | Desk phones that come over the internet cannot call, also not 000 |

**Planned:** lines to a provider, calls in apps and browsers, and voicemail. The guide names them
where a step prepares for them.

| On the machine | Holds |
|---|---|
| `/etc/rusterisk` | The compose file, `.env` with what differs between machines, the three scripts for updates, the keys. Only root |
| `/var/lib/rusterisk` | All data: the database in `server`, what the engine keeps in `engine`, certificates in `tls`. Only root can enter it. One disk, with nothing mounted below it |
| `/run/rusterisk` | The ID of this machine, written new at every start |

## 2. The office, before any machine

These come first, because they are what people have when the system is down.

1. **A mobile phone for 000 in every office,** charged and within reach, and a sticker on every
   desk phone: "If 000 does not ring within 10 seconds, hang up and use the mobile."
2. **A battery for the router and the switch,** and a second way to the internet on the router,
   such as 4G. With the machine in a data centre, no desk phone works while the office has no
   internet, not between desks and not for 000. Ask the provider of the lines to divert the
   numbers when the system cannot be reached.
3. **Visitors get a network whose address outside is not the office's, or none.** One address gets
   only a share of the places on 443 and 5061, and everybody in an office comes from one.
4. **A name for every handset and every socket,** written on it, so that a person on the phone
   can say which one it is.
5. **Only models of desk phones that somebody has tried with this system.** **Planned:** the list
   of them.
6. **A number outside is called once a month** from a desk phone of every office, such as your own
   mobile phone. Nobody dials 000 to try something. **Planned,** until there is a line.

**Look:** go to each office once and ask for the mobile phone. It is there, and it is charged.

## 3. The machine in Google Cloud

### 3.1 The machine

Make it in the console. This has to be so:

| | Choose |
|---|---|
| System | Debian 12 or newer, or Ubuntu 22.04 or newer |
| Size | 2 processors that are not shared, 4 GB of memory, 30 GB of disk, x86-64. Nobody has measured less |
| Network | A new one, for this machine alone, without the rules that Google offers for it. Leave the boxes for HTTP and HTTPS empty |
| Network tag | `rusterisk` |
| Service account | None |
| Metadata and start script | Nothing secret: no password, no private key, no token. The public SSH keys that Google keeps there are fine |
| Disk | One. Nothing of its own for `/var/lib/rusterisk` or a folder below it |
| IPv6 | None |
| What else runs on it | Nothing. No website, no other container, no accounts of other people |

The network `default` of a project is not for this machine. It has rules that Google has made:
`default-allow-ssh`, `default-allow-rdp`, `default-allow-icmp` and `default-allow-internal`. They
let in SSH from everywhere and everything from the other machines of the project, and those other
machines may need them.

**Look:** the page of the machine in the console names the new network and the tag, and no service
account.

### 3.2 Its address

Reserve a public IPv4 address in the region of the machine and give it to the machine. A reserved
address stays when the machine is made anew from a snapshot, so phones and the provider find it
again without waiting.

**Look:** the console shows the address as `Static`, in use by this machine.

### 3.3 Google's firewall

One rule for each row, for incoming connections, each with the tag of the machine as its target.
Everything else stays shut. Do not install or switch on a firewall on the machine itself, and
never reload one there: Google's is the one.

**Make a rule only when the part behind it is there.** Today that is one: TCP 22. The notes of a
release say when the next one is due. A port that is open for nothing is open for whatever comes
there later. **Never make a rule for UDP 5060:** desk phones do not come over the internet on it.

| Port | From | For | From when |
|---|---|---|---|
| TCP 22 | `35.235.240.0/20`, from where Google's own SSH comes, and your address if it is fixed | You | Today |
| TCP 443 | Everyone | Pages, apps and browsers | **Planned:** with the release that says so |
| UDP 3478 | Everyone | The sound of apps and browsers | **Planned:** the same |
| UDP 5062 to 5081 | The networks of the provider of each line | Lines | **Planned:** the same |
| TCP 5061 | The offices, if all their addresses are fixed, see below. Otherwise everyone | Desk phones | **Planned:** the same |
| UDP 10000 to 10519 | The networks of the providers, and whoever may reach 5061 | Sound | **Planned:** the same |

Everyone is `0.0.0.0/0`, and a range is typed as `10000-10519`.

**About 5061.** Google's firewall drops what it does not allow, without a word. So a phone whose
address is no longer allowed shows for minutes that it tries, and no log of ours names it. If a
whole office loses its phones at once, look first whether its public address has changed. Restrict
5061 to the offices only if every way out of an office has a fixed address, also the second one of
part 2, and name them all in the rule. Otherwise leave it open to everyone.

**Look:** the list of firewall rules has one rule that lets something in to this machine. It is
for TCP 22, and it names Google's range and, if it is fixed, your address.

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

**Planned:** certificates. You will need one for each name, as files in
`/var/lib/rusterisk/tls/web` and `/var/lib/rusterisk/tls/phones`, and for desk phones a file with
the roots that they know. A program of ours will order and renew them.

### 3.5 Who can get in

Everybody with the right to change this project, its machines or its snapshots can read and change
everything on the machine. So keep that list short, and let each of these accounts have a second
factor. The same holds for the account at your DNS provider: whoever can change the two names can
get certificates for them.

Sign in with an SSH key, never with a password. At Google, take OS Login with a second factor, or
keys for this machine alone with "Block project-wide SSH keys" switched on. The rule for 22 lets
Google's range in, so the SSH button of the console works. If your own address is not fixed,
connect that way, through Google (IAP). Become root with `sudo -i`.

**Look,** on the machine:

    sshd -T | grep -E '^(passwordauthentication|kbdinteractiveauthentication|permitrootlogin) '
    grep PRETTY_NAME /etc/os-release
    findmnt --target /var/lib
    curl -s -H 'Metadata-Flavor: Google' http://169.254.169.254/computeMetadata/v1/instance/service-accounts/

The first shows three lines: `passwordauthentication no`, `kbdinteractiveauthentication no`, and
`permitrootlogin` with `no` or `without-password`. The second names the system. The third names
`/` as the place that `/var/lib` lies on. The fourth shows nothing. If it shows a name, take the
service account away from the machine before you go on.

If the first shows something else, open a second window and see that your key works. Then:

    printf 'PasswordAuthentication no\nKbdInteractiveAuthentication no\nPermitRootLogin prohibit-password\n' > /etc/ssh/sshd_config.d/00-keys-only.conf
    sshd -t && systemctl reload ssh

## 4. The system on the machine

### 4.1 Updates of the system

Security updates of the system come by themselves, and no update restarts the machine. So a repair
of the kernel counts only after a restart, which [part 9](#9-every-day-and-every-month) looks at
once a month. `tmux` is for later: the scripts are typed in it. `git` fetches this repository.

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

Held means that repairs do not come by themselves either, also not those that keep a container in
its container. Let Docker's list of security advisories send you a mail. A release that repairs
such a fault is installed within a week, when no call is up:
[part 9](#9-every-day-and-every-month).

### 4.4 The files of this repository

    git clone ADDRESS /root/rusterisk
    cd /root/rusterisk

ADDRESS is the address of this repository, where you read this guide. **Planned:** the page of the
release job names the commit that your images were built from, and `git checkout COMMIT` takes
it. Whatever names `deploy/` below is typed in `/root/rusterisk`.

**Look:**

    git rev-parse HEAD
    ls deploy/machine

The first says that commit. The second names `daemon.json`, `machine-id`,
`rusterisk-machine.service` and `rusterisk.conf`.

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

    (cd /var/lib/rusterisk && stat -c '%a %u %g %n' /etc/rusterisk . trial copies server engine tls tls/phones tls/web certificates certificates-state /etc/rusterisk/*)

    700 0 0 /etc/rusterisk
    700 0 0 .
    755 0 0 trial
    700 0 0 copies
    700 10001 10001 server
    700 10002 10002 engine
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
| `RUSTERISK_LOCAL_NETS` | Nothing. Only if desk phones reach this machine through a VPN that ends on it: the network of that VPN, such as `10.8.0.0/24`. Never a network inside `198.18.0.0/15` |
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

**A VPN that ends on this machine** has a port of its own, which needs a rule in 3.3. If it needs
masquerading on this machine, that rule names the network of the VPN as its source, such as
`-s 10.8.0.0/24`, and never everything that leaves by a card.

**Look:**

    grep '^[A-Z_]*=.' /etc/rusterisk/.env

It shows 15 lines. Compare each with the table. It is 16 with port 465, and 13 if your mail server
asks for no name and no password. Until the release job is there, the four images are missing,
and it is 11.

### 5.3 Filling a key

A key is one of the four files of 4.6. A password is typed so that it shows nowhere:

    ( IFS= read -rsp 'The password, then Enter: ' key && printf '%s\n' "$key" > /etc/rusterisk/smtp-password )

A key of several lines is copied into its file: `cat THE_FILE > /etc/rusterisk/apns-key.p8`. Then
delete the file that you copied from, on this machine and on your own. Written like this, a key
keeps its owner and its mode. Do not open one in an editor. A key counts only when its line in
`.env` names it. [9.4](#94-a-key) says how one is changed or taken away.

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

Start nothing yet. The first start has an order of its own, in [part 7](#7-the-first-start).

## 6. A machine in an office

The same guide, with these differences:

| Step | In an office |
|---|---|
| 2 | The machine hangs on the battery of the router and the switch as well. The network for visitors has no way to this machine. The machine stands where only few people can get at it, because whoever takes its disk has every key and all data |
| 3.1 | Any machine of that size with Debian 12 or newer, or Ubuntu 22.04 or newer, and one disk. What is said about a network, a tag, a service account and metadata has no meaning there |
| 3.2, 3.4 | The names point to the public address of the office, which has to be a fixed one. The router has to lead the names back to the machine for people in the office as well |
| 3.3 | There is no firewall of Google, and today the router forwards nothing to the machine. **Planned:** it forwards TCP 443 and UDP 3478, and only TCP 443, for the certificates, if no app is used outside the office. For desk phones outside it forwards TCP 5061 and UDP 10000 to 10519 as well. The router forwards nothing else to it, and above all never UDP 5060 and never TCP 22: desk phones do not come over the internet on 5060. If the office has IPv6, the router lets nothing in to this machine that way. A router or firewall of the office must never drop anything on 5061 without a word: it refuses, so that a phone knows at once that its connection is dead. **Look:** the page of the router lists the ports of this row and no other |
| 3.5 | The step about SSH counts here as well, and more: a new Debian lets people in with a password |
| 4.7 | A machine without an ID in its firmware shows `none`, and so does one whose ID is nothing but `0` and `F`, which is printed on more than one machine of its kind. Then nothing notices data that has come from another machine, and after a restore a person runs `restored` by hand: [part 11](#11-data-that-comes-back) |
| 5.2 | `RUSTERISK_PLACE` is `office`. `RUSTERISK_LOCAL_NETS` names the networks that desk phones are on, such as `192.168.20.0/24`. If it stays empty, every private network counts as one. A phone in a network that is not named gets no answer. |
