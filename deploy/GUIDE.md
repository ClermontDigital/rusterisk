# Installing Rusterisk on a new machine

**NOT FOR USE YET.** Nobody has gone through this guide on a real machine. The scripts and the
compose file that it uses have only run with stand-ins for the server and the engine. The compose
file opens no port yet, so nobody outside the machine reaches what it starts. And Rusterisk has no
line to the outside yet, so nobody can call 000 or any other emergency number with it. Do not use
it as the phone system of an office.

Rusterisk is a phone system for an office, written new in Rust, with a call engine of its own.
This guide leads from an empty machine in Google Cloud to a running installation, and then through
the work of every month. A machine that stands in the office itself differs in a few steps:
[part 6](#6-a-machine-in-an-office) names them. What each part of the system does is in
[`docs/ARCHITECTURE.md`](../docs/ARCHITECTURE.md), and what it can do today is in "What is there
today" there.

## How to read it

- Every step says what to type, and then **Look:** what shows that it worked. Do not go on while a
  look shows something else.
- Type as root. A command that begins with `./` is typed in `/etc/rusterisk`.
- Words in capitals stand for something of your own. `pbx.example.com`, `phones.pbx.example.com`
  and addresses that begin with `192.0.2.` or `198.51.100.` are examples.
- `deploy/` is the folder of that name in this repository, copied to the machine from the commit
  that your images were built from. A command that names it is typed in the folder that it lies
  in.

## Planned

**Planned:** marks what is not built yet. Such a step says what you will need then, and gives
nothing to type. All of them:

| | Where |
|---|---|
| A release job that publishes the images, and whose page names their digests and their commit | 5.2 |
| The lines for 443 and 5061 in the compose file. Until then no port is open | 3.3 |
| The front for desk phones on 5061, with its name | 3.3, 5.2 |
| Certificates, from a program of ours or by hand | 3.4 |
| A unit that starts what is missing after a start of the machine | 4.7 |

## What you need before the first step

- A project in Google Cloud in which you may make a machine, an address and firewall rules.
- The right to set records for two names in DNS: one for the pages, one for desk phones.
- **Planned:** the digests of the four images, read on the page of the release job.
- For each office: its public address, and whether that address is fixed.
- A mailbox that somebody reads every day, for warnings, and a mail server that sends for you.
- A number to test with. Never 000.

## 1. What stands at the end

One machine with four containers. Each runs without root and can write only where the table says.

| Container | Does | When it stops |
|---|---|---|
| `engine` | Calls | No call, also not to 000 |
| `server` | Pages, accounts, the database, mail | Calls go on. Nobody can sign in or change anything |
| `web` | Encrypts the pages on port 443 and passes them to the server | Calls go on. Nobody reaches the pages |
| `phones` | Encrypts the connections of desk phones on port 5061 and passes them to the engine | Desk phones that come over the internet cannot call, also not 000 |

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
3. **Visitors get a network whose address outside is not the office's, or none.** Places on 443
   and 5061 are counted by address, and everybody behind the one address of an office shares them.
4. **A name for every handset and every socket,** written on it, so that a person on the phone
   can say which one it is.
5. **Only models of desk phones that somebody has tried with this system.**
6. **The test number is called once a month** from a desk phone of every office. Nobody dials 000
   to try something.

**Look:** go to each office once and ask for the mobile phone. It is there, and it is charged.

## 3. The machine in Google Cloud

### 3.1 The machine

Make it in the console or with `gcloud`. Whichever way, this has to be so:

| | Choose |
|---|---|
| System | Debian 12, or Ubuntu 22.04 or newer |
| Service account | None |
| Metadata and start script | No password and no key in them, of any kind |
| Disk | One. Nothing of its own for `/var/lib/rusterisk` or a folder below it |
| IPv6 | None |

**Look:** the page of the machine in the console names no service account. On the machine:

    grep PRETTY_NAME /etc/os-release
    findmnt --target /var/lib

The first names the system. The second names `/` as the place that `/var/lib` lies on.

### 3.2 Its address

Reserve a public IPv4 address in the region of the machine and give it to the machine. A reserved
address stays when the machine is made anew from a snapshot, so phones and the provider find it
again without waiting.

**Look:** the page of the address in the console says that it is reserved and in use by this
machine.

### 3.3 Google's firewall

One rule for each line, all for incoming connections to this machine only. Everything else stays
shut. Do not install or switch on a firewall on the machine itself, and never reload one there:
Google's is the one.

| Port | From | For |
|---|---|---|
| TCP 443 | Everyone | Pages, apps and browsers |
| UDP 3478 | Everyone | The sound of apps and browsers |
| UDP 5062 to 5081 | The networks of the provider of each line | Lines |
| UDP 10000 to 10519 | The networks of the providers, and whoever may reach 5061 | Sound |
| TCP 5061 | The offices, where their addresses are fixed. Otherwise everyone | Desk phones |
| TCP 22 | Only where you work from | You |

**Planned:** the compose file has no line for 443 or 5061 yet, and the front for desk phones does
not run yet. So today these two rules lead to nothing.

**About 5061.** Google's firewall drops what it does not allow, without a word. So a phone whose
address is no longer allowed shows for minutes that it tries, and no log of ours names it. If a
whole office loses its phones at once, look first whether its public address has changed. Restrict
5061 to the offices only where their addresses are fixed.

**Look:** the list of firewall rules in the console has these six for this machine, and no other
rule that lets something in.

### 3.4 The two names

Two names, each with one `A` record that is the reserved address, and no `AAAA` record: one for the
pages, such as `pbx.example.com`, and one for desk phones, such as `phones.pbx.example.com`. Never
the same name for both. And one `CAA` record for the domain:

    example.com.  CAA  0 issue "letsencrypt.org; validationmethods=tls-alpn-01"

**Look,** from any computer:

    dig +short A pbx.example.com
    dig +short AAAA pbx.example.com
    dig +short CAA example.com

The first says the reserved address, the second nothing, the third the record above. The same for
the name of the desk phones.

**Planned:** certificates. You will need one for each name, as files in
`/var/lib/rusterisk/tls/web` and `/var/lib/rusterisk/tls/phones`, and for desk phones a file with
the roots that they know. A program of ours will order and renew them.

## 4. The system on the machine

### 4.1 Updates of the system

Security updates of the system come by themselves. The machine never restarts by itself. `tmux`
is for later: the scripts are typed in it.

    apt-get update && apt-get install unattended-upgrades tmux

**Look:**

    apt-config dump | grep -E 'Periodic::Unattended-Upgrade |Automatic-Reboot '

It shows `APT::Periodic::Unattended-Upgrade "1";`, and no line that says `Automatic-Reboot "true";`.

### 4.2 The clock

**Look:**

    timedatectl show --property NTPSynchronized --value

It says `yes`. If not, put that right first: certificates and the codes for signing in go by the
clock.

### 4.3 Docker

Install Docker Engine and the Compose plugin from Docker's own package source, as Docker's page
for your system says, and not the packages of the system. Then hold them, so that no update of
Docker comes by itself:

    apt-mark hold docker-ce docker-ce-cli containerd.io docker-compose-plugin

**Look:**

    docker version --format '{{.Server.Version}}'
    docker compose version --short
    apt-mark showhold

The first says 25 or newer, the second 2.17.0 or newer, the third names the four packages. Held
means that repairs do not come by themselves either: [part 9](#9-every-day-and-every-month) says
what to do about that each month.

### 4.4 Containers that go on while Docker starts again

Before the first container exists. If `/etc/docker/daemon.json` is there already, add the line
`"live-restore": true` to it by hand. Otherwise:

    install -m 0644 deploy/machine/daemon.json /etc/docker/daemon.json
    systemctl restart docker

**Look:**

    docker info --format '{{.LiveRestoreEnabled}}'

It says `true`. Never change this file again while containers run.

### 4.5 The folders, and the files of the keys

    install -m 0644 deploy/machine/rusterisk.conf /etc/tmpfiles.d/rusterisk.conf
    systemd-tmpfiles --create /etc/tmpfiles.d/rusterisk.conf

At every start of the machine, systemd makes them again if one is missing, and puts owners and
modes right. Nobody makes one of them by hand.

**Look:**

    cd /var/lib/rusterisk && stat -c '%a %u %g %n' /etc/rusterisk . trial copies server engine tls tls/phones tls/web certificates certificates-state /etc/rusterisk/*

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
They are empty until one is used.

### 4.6 The ID of the machine

The server knows by it when its data has come from another machine.

    install -m 0700 deploy/machine/machine-id /etc/rusterisk/machine-id
    install -m 0644 deploy/machine/rusterisk-machine.service /etc/systemd/system/rusterisk-machine.service
    systemctl daemon-reload
    systemctl enable --now rusterisk-machine.service

**Look:**

    systemctl is-active rusterisk-machine.service
    cat /run/rusterisk/machine

The first says `active`. The second shows one line of letters, digits and hyphens, and not
`none`. Nobody ever writes or copies that file by hand.

### 4.7 After a start of the machine

Docker starts again what ran before.

**Planned:** a unit that starts an engine or a front that did not run when the machine went
down. Until then, look after every start of the machine:

    cd /etc/rusterisk && docker compose ps

**Look:** `engine`, `server` and `web` are there and running, and `phones` if you use it.

## 5. The files of the installation

### 5.1 Into `/etc/rusterisk`

    install -m 0600 deploy/compose.yaml /etc/rusterisk/compose.yaml
    install -m 0700 deploy/update-server deploy/back-server deploy/replace /etc/rusterisk/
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
| `ENGINE_IMAGE`, `PHONES_IMAGE`, `WEB_IMAGE`, `SERVER_IMAGE` | For each a name with its digest, `NAME@sha256:...`. **Planned:** you read them on the page of the release job, and never take one from a mail. After the first start only the scripts change these lines |
| `RUSTERISK_PLACE` | `cloud` |
| `RUSTERISK_LOCAL_NETS` | Nothing. Only if desk phones reach this machine through a VPN that ends on it: the network of that VPN, such as `10.8.0.0/24`. Never a network inside `198.18.0.0/15` |
| `RUSTERISK_NAME` | The name of the pages: `pbx.example.com` |
| `RUSTERISK_URL` | `https://pbx.example.com` |
| `RUSTERISK_WS_URL` | `wss://pbx.example.com/ws` |
| `RUSTERISK_PHONES_NAME` | Nothing. **Planned:** the name of the desk phones, once they come over 5061 |
| `RUSTERISK_TIMEZONE` | The time zone of the offices, such as `Australia/Brisbane` |
| `RUSTERISK_WARNING_MAIL` | The mailbox that somebody reads every day. Without it nothing tells you that something is wrong |
| `RUSTERISK_MAIL_FROM` | The address that mail comes from |
| `RUSTERISK_SMTP_SERVER` | The mail server and its port, such as `mail.example.com:587` |
| `RUSTERISK_SMTP_USER` | The name to sign in there with |
| `RUSTERISK_SMTP_PASSWORD_FILE` | `/run/secrets/smtp-password`, and then fill that key, see 5.3 |

Every other line stays empty until you need it. `docs/ARCHITECTURE.md` says what each one means.

**Look:**

    grep -c '^[A-Z_]*=.' /etc/rusterisk/.env

It counts the lines that have a value: 15 with the table above.

### 5.3 Filling a key

A key is one of the four files of 4.5. For the password of the mail server:

    cat > /etc/rusterisk/smtp-password

Paste the password, press Enter, then Ctrl-D. Written like this, the file keeps its owner and its
mode. Do not open it in an editor. A key counts only when its line in `.env` names it.

**Look:**

    stat -c '%a %u %g %s' /etc/rusterisk/smtp-password

It says `400 10001 10001` and a size that is not 0.

### 5.4 Three looks before the first start

**Each bridge has a fixed network that no phone is on.** So nothing else on this machine may use
`198.18.0.0/15`:

    ip route get 198.18.0.1
    ip route get 192.0.2.1
    docker network ls

**Look:** the first two name the same way out, the same `via` and the same `dev`. The third shows
`bridge`, `host` and `none`, and nothing else.

Then let Docker read the two files:

    cd /etc/rusterisk && docker compose config --quiet

**Look:** it says nothing. If it names a line, put that line right. If it shows a line of `.env`,
look for a password in what it printed before you send that to anybody.

## 6. A machine in an office

The same guide, with these differences:

| Step | In an office |
|---|---|
| 2 | The machine hangs on the battery of the router and the switch as well |
| 3.1 | Any machine with Debian 12, or Ubuntu 22.04 or newer, and one disk. What is said about a service account and metadata has no meaning there |
| 3.2 | The names point to the public address of the office, which has to be a fixed one |
| 3.3 | There is no firewall of Google. The router of the office forwards TCP 443 and UDP 3478 to the machine, and none at all if no app is used outside the office. **Planned:** for desk phones outside it forwards TCP 5061 and UDP 10000 to 10519 as well. A router or firewall of the office must never drop anything on 5061 without a word: it refuses, so that a phone knows at once that its connection is dead |
| 4.6 | A machine without an ID in its firmware shows `none`. Then nothing notices data that has come from another machine, and after a restore a person runs `restored` by hand |
| 5.2 | `RUSTERISK_PLACE` is `office`. `RUSTERISK_LOCAL_NETS` stays empty if the desk phones are in the usual private networks, and otherwise names their networks |
