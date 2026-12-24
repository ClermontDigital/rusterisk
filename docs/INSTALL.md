# Installing Rusterisk in an office

> **Do not follow this guide yet.** It was written for an earlier version that used Asterisk, and it cannot work any more. The guide for the new engine will replace it. To try the engine, see "Try it" in the [README](../README.md).

**These phones cannot call emergency services. Keep another phone for that, such as a mobile phone, and write on every desk phone that it cannot.**

Rusterisk has no phone line yet. The phones in this guide can call each other and nobody else. That is why no emergency number works on them.

This guide is for the person who looks after the office, together with someone who knows Linux and the router. Allow half a day. Do the steps in order. Each one says what you should see, and what to do if you see something else.

Every command can be copied as it stands. Type commands on the machine that will be the phone system, or over SSH from another one. Some steps set a value once at the top, such as `name=pbx.example.com`. Put your own there. Later commands in the same step use it.

## Contents

1. [What you need](#1-what-you-need)
2. [Prepare the machine](#2-prepare-the-machine)
3. [Install Docker](#3-install-docker)
4. [Name and router](#4-name-and-router)
5. [Firewall](#5-firewall)
6. [Install Rusterisk](#6-install-rusterisk)
7. [Start it](#7-start-it)
8. [Make the key for the backups](#8-make-the-key-for-the-backups)
9. [Test it](#9-test-it)
10. [Look after it](#10-look-after-it)
11. [When something is wrong](#11-when-something-is-wrong)
12. [A new machine](#12-a-new-machine)

## 1. What you need

| What | Why |
|---|---|
| A machine for this only, with 4 GB of memory, 2 processor cores and a 120 GB SSD | Other programs on it could reach the control port of the phone system. Messages, backups and the copy that an update makes need the space |
| Debian 13 or Ubuntu Server 24.04 on it | This guide was written for these |
| A fixed public address for the internet connection | Mobile phones outside the office look for the phone system there. Ask your provider. An address that several customers share does not work |
| A name for the phone system, such as `pbx.example.com` | Browsers and mobile phones use the name, never the address |
| Access to your router, and to the DNS settings of your domain | For step 4 |
| A password manager, and paper | For the key of the backups. **Without that key every backup is useless** |
| A small battery (UPS) for the machine and the router | A power cut ends all calls |

## 2. Prepare the machine

1. In the BIOS of the machine, find the setting for what happens after a power cut. It is often called "Restore on AC power loss". Choose "Power on".
2. In your router, give the machine a fixed address in the office network. This is often called "DHCP reservation".
3. Install the few programs that this guide uses:

   ```sh
   sudo apt update && sudo apt install --yes ca-certificates curl git nano openssl
   ```

4. See if the clock sets itself:

   ```sh
   timedatectl show --property NTPSynchronized --value
   ```

   You should see `yes`. If you see `no`, run the next command, wait five minutes and look again. When the clock is wrong, nobody can sign in.

   ```sh
   sudo timedatectl set-ntp true
   ```

## 3. Install Docker

Docker runs the parts of the phone system. Take it from Docker's own packages, because those of Debian and Ubuntu are too old.

```sh
sudo install -m 0755 -d /etc/apt/keyrings
. /etc/os-release
sudo curl -fsSL "https://download.docker.com/linux/$ID/gpg" -o /etc/apt/keyrings/docker.asc
sudo chmod a+r /etc/apt/keyrings/docker.asc
echo "deb [signed-by=/etc/apt/keyrings/docker.asc] https://download.docker.com/linux/$ID $VERSION_CODENAME stable" | sudo tee /etc/apt/sources.list.d/docker.list
sudo apt update
sudo apt install --yes docker-ce docker-ce-cli containerd.io docker-buildx-plugin docker-compose-plugin
```

Now tell Docker to leave the phones alone when it is updated itself. Without this, every update of Docker ends all calls. The first line shows whether the machine has such a file already.

```sh
cat /etc/docker/daemon.json
```

You should see `No such file or directory`. If you see something else, add `"live-restore": true` to what is there, and skip the first line of the next block.

```sh
echo '{ "live-restore": true }' | sudo tee /etc/docker/daemon.json
sudo systemctl restart docker
sudo docker info --format 'Docker {{.ServerVersion}}, live restore: {{.LiveRestoreEnabled}}'
sudo docker compose version
```

You should see Docker 28 or later, `live restore: true`, and Compose 2.38 or later. If an older version appears, a package from another source is in the way. Docker's page "Install Docker Engine" says how to remove it.

Never set `"userland-proxy": false` in this file. It would let other machines reach the control port of the phone system.

## 4. Name and router

**Forward the ports before you start the phone system.** It asks for its certificate when it starts, and Let's Encrypt then connects to port 443 to see if the name is yours.

1. In the DNS settings of your domain, make an `A` record. It leads from the name of the phone system to your public address. Do not make an `AAAA` record.
2. If your domain has `CAA` records, one of them has to allow `letsencrypt.org`.
3. In your router, forward these to the fixed address of the machine:

   | Port | For |
   |---|---|
   | TCP 443 | Web pages and mobile phones |
   | UDP 10000 to 11999 | The sound of calls with mobile phones |

   **Never forward port 5060.** Strangers look for that port all day, to make calls that you would pay for.

4. See if the name leads to your public address. Put your own name into the first line:

   ```sh
   name=pbx.example.com
   getent ahostsv4 "$name" | awk 'NR == 1 { print $1 }'
   ```

   You should see your fixed public address. If you see nothing, wait an hour, because DNS takes time. If you see an address that begins with `10.`, `192.168.` or `172.16.` to `172.31.`, your own network has an entry for the name. That is fine if it is the address of this machine.

**If you cannot have a public name,** or want to use a certificate of your own, step 6 shows how. You still need a name that your phones can find.

**If the phones in the office cannot open the name later,** but mobile phones outside can, your router does not let the office reach its own public address. There are two ways to put that right. The better one is an entry for the name in the DNS of your router or office, which leads to the fixed address of the machine. The other one is a setting called "NAT loopback" or "hairpin NAT". With it, the whole office looks like one address to the phone system, and shares one limit.

## 5. Firewall

A firewall is a second lock behind the router. **If the machine itself has a public address, you must have one,** and must not go on without it.

The first two lines find your office network. You should see it, such as `192.168.1.0/24`.

```sh
card=$(ip -4 route show default | awk '{ print $5; exit }')
office=$(ip -4 route show dev "$card" scope link | awk '{ print $1; exit }')
echo "$office"
```

**If you see nothing, or something else than your office network, do not go on.** Set it by hand first, for example with `office=192.168.1.0/24`. The next lines let only that network use SSH, so with a wrong value you lock yourself out.

```sh
sudo apt install --yes ufw
sudo ufw default deny incoming
sudo ufw allow from "$office" to any port 22 proto tcp
sudo ufw allow from "$office" to any port 5060 proto udp
sudo ufw allow 10000:11999/udp
sudo ufw --force enable
sudo ufw status
```

You should see `Status: active` and these rules. Port 443 is not among them, because Docker opens it by itself. Open a second SSH connection now, before you close this one. If that does not work, run `sudo ufw disable` in the first one and look at `$office` again.

If desk phones are in another network than the machine, for example in one for phones only, allow that network to use port 5060 too.

## 6. Install Rusterisk

Each release is in a folder of its own. Put the number of the newest release into the first line. The [list of releases](https://github.com/ClermontDigital/rusterisk/releases) has it.

```sh
release=0.1.0
sudo mkdir -p /opt/rusterisk
sudo git clone --depth 1 --branch "v$release" https://github.com/ClermontDigital/rusterisk.git "/opt/rusterisk/$release"
sudo "/opt/rusterisk/$release/rusterisk" install
```

This builds the phone system, which can take an hour. You should see `Installed` at the end. If it stops earlier, the last lines say why. You can run the last command again as often as you like.

Now fill in the settings. The file explains each one.

```sh
sudo nano /etc/rusterisk/site.env
```

You need `RUSTERISK_NAME`, `RUSTERISK_TIMEZONE` and `RUSTERISK_EXTERNAL_ADDRESS`. Write the name in small letters. Press Ctrl+O and Enter to save, and Ctrl+X to leave.

**Only if you bring your own certificate:** set `RUSTERISK_CERTIFICATE=own` in the same file. Then go to the folder with the two files. `fullchain.pem` has the certificate and those of the authority above it, and `key.pem` has its private key.

```sh
sudo install -o 10003 -m 0400 key.pem /etc/rusterisk/certificate/key.pem
sudo install -m 0444 fullchain.pem /etc/rusterisk/certificate/fullchain.pem
```

Run the same two commands when you have a new certificate. It is used within ten minutes, without a restart. Every browser and mobile phone has to trust the authority that made it.

**Only if you publish the mobile app yourself:** the keys for waking phones go into `/etc/rusterisk/push`. "Sending pushes" in [ARCHITECTURE.md](ARCHITECTURE.md) says how.

## 7. Start it

```sh
sudo rusterisk start
```

You should see `The phone system runs.` within three minutes. Then let the machine look at itself:

```sh
sudo rusterisk check
```

It will say that there are no backups. That is right for now, and step 8 changes it. If it says anything else, do what it says, or look in [step 11](#11-when-something-is-wrong). The certificate can take a few minutes. If you forgot to forward port 443, do it now, and run `sudo rusterisk start` again. Otherwise the phone system tries again only after a while, in the end only once a day.

Now make the first account. Open the name of your phone system in a browser, such as `https://pbx.example.com`. The page asks for a setup code. This shows it:

```sh
sudo docker exec rusterisk-site-server-1 cat /data/setup-code
```

**Use the name, never the address of the machine.** The phone system answers only to its name. Whoever types `https://192.168.1.10` sees that the browser cannot make a secure connection, in Chrome with `ERR_SSL_UNRECOGNIZED_NAME_ALERT`. Whoever types the name with `http://` instead of `https://` gets no answer at all. Neither is a fault. Give everyone a bookmark.

The page then shows ten recovery codes. Keep them in the password manager. They let you in if you lose your phone.

## 8. Make the key for the backups

A backup holds everything: accounts, passwords of phones, voicemail, who called whom, and the key that protects the authenticator codes. So every backup is locked, and the key that opens it is not on the machine.

**Whoever has the key can read every backup. Without it, nobody can, and every backup is useless.** Decide now who keeps it. We suggest that the manager keeps the key, and the IT helper keeps the backups.

```sh
sudo rusterisk backup-key
```

You see the key once. It is one line that begins with `AGE-SECRET-KEY-1`.

1. Save it in the password manager of the office.
2. Write it on paper too, or print it. Keep the paper in another building, such as in a safe or at home.
3. Copy the key from the password manager and paste it when the command asks. So you know that it was saved well.

Never save the key on the phone system, or beside the backups. Now make the first backup:

```sh
sudo rusterisk backup
```

You should see `Saved`, and the name of the file. From now on the machine makes one every night, and keeps the last seven.

**Copy the backups to another place,** or a fire or a thief takes them too. This puts the newest one into your own folder. It is locked, so it may be there:

```sh
newest=$(sudo sh -c 'ls -t /var/backups/rusterisk/*.age | head -n 1')
sudo install -o "$USER" -m 0600 "$newest" "$HOME/"
ls -l "$HOME"/rusterisk-*.age
```

Fetch it from there with `scp`, or with whatever makes your other backups. Do this every week, or have it done by itself.

## 9. Test it

Do this before anyone relies on the phones.

1. `sudo rusterisk check` says `Everything that this machine can check is right.`
2. On the web pages, add two extensions. Connect a desk phone to one of them. It needs the username and the password that the page shows, and as its server the fixed office address of the machine, such as `192.168.1.10`.
3. Pair a mobile phone with the other one. Call the desk phone with the mobile phone on the office Wi-Fi. Talk in both directions. Then switch Wi-Fi off, and call again over mobile data. Then call the mobile phone from the desk phone.

   | What happens | What to do |
   |---|---|
   | Only the call over Wi-Fi fails | See the end of step 4 |
   | Only the call over mobile data fails | Look at the two port forwardings in step 4, and at `RUSTERISK_EXTERNAL_ADDRESS` |
   | It rings, but there is no sound | UDP 10000 to 11999 does not reach the machine. Look at steps 4 and 5 |

4. From another network, such as at home, look at which ports are open. Put your own name into the first line. You need the program `nmap`.

   ```sh
   name=pbx.example.com
   sudo nmap -Pn -p 22,80,443,5038,5060,8080,8088 "$name"
   sudo nmap -Pn -sU -p 5060 "$name"
   ```

   Only 443 may be `open`. All others have to be `filtered` or `closed`. For the second command, `open|filtered` is right as well. If another one is open, look at your router first, and then at step 5.

5. Pull the power plug of the machine once, and put it back. After about five minutes, call again. If the phones do not come back, look at the setting in step 2 and run `sudo rusterisk check`.
6. Restore a backup on a spare machine, as in [step 12](#12-a-new-machine). **A backup that nobody has ever restored is only a hope.** Do that once a year. Unplug the spare machine from the network before you run `restore`, or phones could find the wrong one. What `check` then says about the network is to be expected.

## 10. Look after it

**Every week:** run `sudo rusterisk check`, and copy the newest backup to another place.

**To change a setting:** change the file, and then start. If calls can end, it asks you first.

```sh
sudo nano /etc/rusterisk/site.env
sudo rusterisk start
```

**To install a new release:** do it in the evening, because all calls end for a few minutes. Read what has changed first, and make a backup. Put the number of the new release into the first line.

```sh
release=0.2.0
sudo rusterisk backup
sudo git clone --depth 1 --branch "v$release" https://github.com/ClermontDigital/rusterisk.git "/opt/rusterisk/$release"
sudo "/opt/rusterisk/$release/rusterisk" update
```

It gets everything ready first, which can take an hour, and calls go on. Then it says for how long the phones will be away, and waits for `yes`. If the new release does not start, the old one comes back by itself. Run `sudo rusterisk check` afterwards.

**If the new release has a fault,** this brings the old one back, with everything as it was at the time of the update. All calls end, for about two minutes. What has happened since then is put aside: messages, new phones and changes. Phones that you removed since then come back, so remove them again.

```sh
sudo rusterisk back
```

**To go back to a backup:** you need the key from step 8. Put the name of the file into the first line. `sudo ls /var/backups/rusterisk` shows them all.

```sh
file=/var/backups/rusterisk/rusterisk-2026-12-31-031500.tar.age
sudo rusterisk restore "$file"
```

It checks the whole backup first, while calls go on. Then it says what will happen, and waits for `yes`. `sudo rusterisk back` undoes this too.

**If someone has lost their password and their recovery codes,** this gives them a new setup code. Put their name in the place of `anna`:

```sh
sudo docker exec -it rusterisk-site-server-1 rusterisk-server reset-account anna
```

**If the connection breaks off while a command runs,** or you press Ctrl+C: the phone system is then what it was before, or what it was going to be, and never something between. If the phones were stopped, they start again by themselves. What was still to be said is in `/var/log/rusterisk.log`. Run the command again to finish it.

## 11. When something is wrong

`sudo rusterisk check` changes nothing, so you can run it at any time. Each problem has a line `To do`. This table says more.

| It says | What it means |
|---|---|
| Docker is too old | Do step 3 again |
| Updates of Docker end all calls | `live-restore` is missing in `/etc/docker/daemon.json`. See step 3 |
| … does not start with this machine | After a power cut, the phones would stay silent, or the nightly backup would stop |
| The clock does not set itself | The codes of authenticator apps depend on the time. See step 2 |
| Docker opens the control port | Someone has set `userland-proxy` to `false`. See the end of step 3 |
| This machine is on the internet without a firewall | Do step 5 now |
| Your network uses the same addresses | Office and phone system would confuse each other. Set `RUSTERISK_BRIDGE` to three other numbers, such as `172.30.78` |
| The part … says | The sentence after it comes from that part. Mostly a setting in `site.env` is wrong |
| The part … does not run | `proxy` and `relay` are for mobile phones and web pages, `server` is for changes, and `asterisk` makes the calls |
| There is no certificate yet | Nobody can open the web pages, and mobile phones cannot connect. Desk phones work. Mostly port 443 does not reach the machine, or the name leads somewhere else. See step 4 |
| The certificate is not renewed | Everything works until the day that it says. If the reason has `CAA` in it, see point 2 of step 4. If it has `connection` or `timeout` in it, see point 3 |
| The web pages do not answer | Desk phones go on working. Nobody can change anything until this is put right |
| There are no backups | Do step 8 |
| The last backup is older than two days | Run `sudo rusterisk backup`, and see what it says. Mostly the disk is full |

Other things that commands can say:

| It says | What to do |
|---|---|
| Not enough free disk space | It never uses the last 2 GB, because voicemail and call records need them. Copy old backups to another place and delete them here, or get a larger disk |
| Another rusterisk command is running | Wait. The nightly backup starts at 3:15, and an update in another window may be waiting for its `yes` |
| `/etc/rusterisk/state` is damaged | This file says which release runs with which data. Do not delete it. The phones that run now go on. Restart nothing, and get help |
| That did not start | The phones of before are starting again. The reason is in the lines above. `sudo rusterisk check` may say more |

## 12. A new machine

After a fire or a theft, or for the test in step 9. You need a backup and its key.

1. Do steps 2, 3 and 5 on the new machine. For a real move, let the router forward to the new machine.
2. Do step 6 up to `install`, with the same release or a newer one. **Do not fill in `site.env`.** The settings come out of the backup, with the certificate and the keys.
3. Copy the backup to the new machine, and put its name into the first line:

   ```sh
   file=$HOME/rusterisk-2026-12-31-031500.tar.age
   sudo rusterisk restore "$file"
   ```

4. Run `sudo rusterisk check`. If the public address is a new one, change it in `/etc/rusterisk/site.env` and in DNS, and run `sudo rusterisk start`.
5. Phones that were removed after the backup was made work again. Remove them once more. If the old machine was stolen, give every desk phone a new password, pair the mobile phones again, and make a new backup key.
