#!/usr/bin/env python3
"""Tests the command "rusterisk" without Docker, on a pretend machine in a temporary folder.

    tests/command/test.py            everything
    tests/command/test.py update     only what has "update" in its name

It runs on the only phone system of an office. So each command is stopped after every single step
that it takes: by Ctrl-C, by a lost connection, by a power cut, and by a step that fails. Then
"rusterisk start" runs, as it does when a machine boots. Each time, the phones must work again,
with all of the old data or all of the new, and running the command again must finish the work.
"""
import concurrent.futures
import os
import pty
import re
import select
import shutil
import signal
import stat
import subprocess
import sys
import tempfile
import termios
import threading
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
# Any other program is not found, so that a new one cannot be forgotten here.
ONLY_READS = "awk cat dirname grep head id ls sed sh sort tail tr wc".split()
CHANGES_THINGS = """docker sync mv rm cp mkdir rmdir install find systemctl flock date df stty ip ufw
    firewall-cmd timedatectl curl openssl timeout sha256sum""".split()
VOLUMES = "asterisk-lib asterisk-spool generated proxy-data server-data voicemail".split()
SERVICES = "asterisk proxy relay server".split()
OLD, OLDER = "2026-01-01-000001", "2025-12-01-000001"
SHELL = shutil.which("dash") or "/bin/sh"
WORKERS = int(os.environ.get("WORKERS", "2"))
SECRET = "AGE-SECRET-KEY-1PRETEND"
PUBLIC = "age1pretend"
SETTINGS = "RUSTERISK_NAME=pbx.example\nRUSTERISK_TIMEZONE=UTC\nRUSTERISK_CERTIFICATE=automatic\n"

# What the programs in a container do, as far as it matters here.
INNER = {
    "age-keygen": f"echo '# created: today'; echo '# public key: {PUBLIC}'; echo '{SECRET}'\n",
    # The last line stands for the sums with which the real one finds a file that was cut off.
    "age": f"""if [ "$1" = -r ]; then echo "for $2"; base64; echo END; exit; fi
[ "$1 $2 $3" = "-d -i -" ] || exit 1
read -r key
cat "$4" > "$WORLD/locked-file"
[ "$key" = {SECRET} ] && [ "$(head -n 1 "$WORLD/locked-file")" = "for {PUBLIC}" ] &&
  [ "$(tail -n 1 "$WORLD/locked-file")" = END ] || {{ echo "age: wrong key or damaged file" >&2; exit 1; }}
sed '1d; $d' "$WORLD/locked-file" | base64 -d
""",
    # Marks the data as safe from a power cut.
    "sync": """data=${PWD#"$WORLD/volumes/"}; echo "${data%%/*}" >> "$WORLD/durable-data"\n""",
}


class Wrong(Exception):
    pass


def need(true, *why):
    if not true:
        raise Wrong(" ".join(map(str, why)))


class Machine:
    """A pretend machine, with release 0.1.0 in use and 0.2.0 unpacked beside it."""

    def __init__(self, folder):
        self.world = folder
        self.etc = folder / "etc"
        self.backups = folder / "backups"
        self.input = "yes\n"

    def build(self):
        for name in ("bin", "inner", "containers", "images", "once", "volumes", "enabled", "ids", "sbin", "units",
                     "conf/br-1"):
            (self.world / name).mkdir(parents=True)
        for name in CHANGES_THINGS:
            (self.world / "bin" / name).symlink_to(HERE / "standin")
        for name in ONLY_READS:
            (self.world / "bin" / name).symlink_to(shutil.which(name))
        for name, body in INNER.items():
            path = self.world / "inner" / name
            path.write_text("#!/bin/sh\n" + body)
            path.chmod(0o755)
        for release in ("0.1.0", "0.2.0"):
            self.unpack(release)
        self.write("used", 1000)
        self.write("free", 100_000_000)
        self.write("clock", 100000)
        self.write("docker-version", "28.1.0")
        self.write("clock-set", "yes")
        self.write("addresses", "2: eth0 inet 192.168.1.10/24 brd 192.168.1.255 scope global eth0")
        self.write("certificate", "notAfter=Mar 10 06:00:00 2027 GMT")
        self.write("routes", "default via 192.168.1.1 dev eth0\n172.30.77.0/28 dev br-1 proto kernel")
        self.write("conf/br-1/route_localnet", "0")

    def write(self, name, value):
        (self.world / name).write_text(f"{value}\n")

    def unpack(self, release):
        """Puts a release in its place, with this machine's folders in it instead of the real ones."""
        folder = self.world / "opt" / release
        (folder / "host").mkdir(parents=True)
        (folder / "compose.production.yaml").touch()
        for name in ("rusterisk", *(f"host/{path.name}" for path in (ROOT / "host").iterdir())):
            text = (ROOT / name).read_text()
            for old, new in (("/etc/systemd/system", "units"), ("/etc/rusterisk", "etc"), ("/opt/rusterisk", "opt"),
                             ("/var/backups/rusterisk", "backups"), ("/run/rusterisk", "run"),
                             ("/var/log/rusterisk.log", "log.txt"), ("/usr/local/sbin", "sbin"),
                             ("/proc/sys/net/ipv4/conf", "conf")):
                text = text.replace(old, str(self.world / new))
            text = text.replace("\nroot=0\n", f"\nroot={os.getuid()}\n").replace("#!/bin/sh", f"#!{SHELL}")
            (folder / name).write_text(text)
            (folder / name).chmod(0o755)

    def installed(self, previous=False, backups=0):
        """As if it had been in use for a while."""
        self.etc.mkdir(mode=0o700)
        self.backups.mkdir(mode=0o700)
        for name in ("certificate", "push"):
            (self.etc / name).mkdir()
        self.private("site.env", SETTINGS)
        self.private("backup.pub", PUBLIC + "\n")
        shutil.copy(self.world / "opt/0.1.0/host/rusterisk", self.world / "sbin/rusterisk")
        for unit in ("docker.service", "rusterisk.service", "rusterisk-backup.timer"):
            (self.world / "enabled" / unit).touch()
        self.data(OLD, "v1 today")
        if previous:
            self.data(OLDER, "v1 last month")
            self.state("0.1.0", OLD, "0.1.0", OLDER)
        else:
            self.state("0.1.0", OLD)
        for part in ("proxy", "server", "asterisk"):
            (self.world / "images" / f"localhost~rusterisk-site~{part}:0.1.0").touch()
        for service in SERVICES:
            self.write(f"containers/{service}", f"0.1.0 {OLD} running")
            self.write(f"ids/{service}", "old")
        for number in range(backups):
            self.write(f"backups/rusterisk-2026-01-{number + 1:02}-031500.tar.age", "older")

    def settings(self):
        path = self.etc / "site.env"
        return path.read_text() if path.exists() else ""

    def private(self, name, text):
        (self.etc / name).write_text(text)
        (self.etc / name).chmod(0o600)

    def state(self, *values):
        names = ("RELEASE", "RUSTERISK_DATA", "PREVIOUS_RELEASE", "PREVIOUS_DATA")
        values += ("",) * (4 - len(values))
        self.private("state", "".join(f"{name}={value}\n" for name, value in zip(names, values)))
        shutil.copy(self.etc / "state", self.world / "durable-state")

    def data(self, name, database):
        for volume in VOLUMES:
            (self.world / "volumes" / name / volume).mkdir(parents=True)
        (self.world / "volumes" / name / "server-data/rusterisk.db").write_text(database + "\n")
        (self.world / "volumes" / name / "server-data/totp-key").write_text("totp\n")
        (self.world / "volumes" / name / "voicemail/message").write_text(f"of {database}\n")
        with open(self.world / "durable-data", "a") as file:
            print(name, file=file)

    # --- Running a command ---

    def environment(self, step, doom):
        (self.world / "steps").write_text("")
        return {"PATH": str(self.world / "bin"), "REAL_PATH": os.environ["PATH"],
                "WORLD": str(self.world), "ETC": str(self.etc), "STEP": str(step), "DOOM": doom or "",
                "COPYFILE_DISABLE": "1", "HOME": "/"}

    def run(self, *command, step=0, doom=None, release=None):
        """Runs a command, and returns its exit code. What it printed is in self.said."""
        script = self.world / "opt" / release / "rusterisk" if release else self.world / "sbin/rusterisk"
        environment = self.environment(step, doom)
        with open(self.world / "terminal", "wb") as terminal:
            # What it prints goes through another program, which can be killed as a terminal can.
            reader = subprocess.Popen(["cat"], stdin=subprocess.PIPE, stdout=terminal)
            self.write("reader", reader.pid)
            child = subprocess.Popen([script, *command], env=environment, stdin=subprocess.PIPE,
                                     stdout=reader.stdin, stderr=subprocess.STDOUT, start_new_session=True, umask=0o022)
            reader.stdin.close()
            try:
                child.communicate(self.input.encode(), timeout=60)
            except BrokenPipeError:
                child.wait(60)
            except subprocess.TimeoutExpired:
                os.killpg(child.pid, signal.SIGKILL)
                raise Wrong("it hangs") from None
            reader.wait(60)
        self.said = (self.world / "terminal").read_text()
        self.check_secrets()
        return child.returncode

    def run_in_terminal(self, *command, answers=(), step=0, doom=None):
        """The same in a real terminal. `answers` are pairs: what to wait for, and what to type then."""
        main, side = pty.openpty()
        self.write("reader", 999999)
        child = subprocess.Popen(
            [self.world / "sbin/rusterisk", *command], env=self.environment(step, doom),
            stdin=side, stdout=side, stderr=side, start_new_session=True, umask=0o022,
            preexec_fn=lambda: __import__("fcntl").ioctl(0, termios.TIOCSCTTY, 0))
        said, answers, until = "", list(answers), time.monotonic() + 60
        while time.monotonic() < until:
            if select.select([main], [], [], 0.05)[0]:
                try:
                    more = os.read(main, 65536).decode()
                except OSError:
                    more = ""
                said += more
                if not more:
                    child.wait(60)
                    break
            elif child.poll() is not None:
                break
            if answers and answers[0][0] in said:
                os.write(main, (answers.pop(0)[1] + "\n").encode())
        else:
            os.killpg(child.pid, signal.SIGKILL)
            raise Wrong("it hangs", said)
        self.said = said
        self.echo = bool(termios.tcgetattr(main)[3] & termios.ECHO)
        os.close(main)
        os.close(side)
        return child.returncode

    def steps(self):
        return [line.split(" ", 1)[1] for line in (self.world / "steps").read_text().splitlines()]

    def power_cut(self, lost):
        """What is left after one. If `lost`, nothing that was not saved with "sync" is."""
        shutil.rmtree(self.world / "run", ignore_errors=True)
        if not lost:
            return
        durable = self.world / "durable"
        safe = set(durable.read_text().split()) if durable.exists() else set()
        if (self.world / "durable-state").exists():
            ran = {path.read_text().strip() for path in (self.world / "containers").iterdir()}
            (self.etc / "state").unlink(missing_ok=True)
            shutil.copy(self.world / "durable-state", self.etc / "state")
            release, data, *_ = self.now()
            need(ran <= {f"{release} {data} made", f"{release} {data} running"},
                 "the phones ran already with what a power cut takes back:", ran)
        else:
            (self.etc / "state").unlink(missing_ok=True)
        for path in (*self.etc.glob("*"), *self.backups.glob("*"), *(self.world / "units").glob("*"),
                     *(self.world / "sbin").glob("*")):
            if path.is_file() and path.name != "state" and str(path.stat().st_ino) not in safe:
                path.write_text("")
        durable = self.world / "durable-data"
        safe = set(durable.read_text().split()) if durable.exists() else set()
        for data in (self.world / "volumes").iterdir():
            if data.name not in safe:
                for path in data.glob("*/*"):
                    if path.is_file():
                        path.write_text("lost\n")

    # --- What has to be true ---

    def check_secrets(self):
        wrong = self.world / "wrong"
        need(not wrong.exists(), wrong.exists() and wrong.read_text())
        # Not on a command line, not on the screen, and not in any file.
        for path in self.world.rglob("*"):
            if path.is_file() and not path.is_symlink() and path.parent.name != "inner":
                need(SECRET.encode() not in path.read_bytes(), "the key of the backups is in", path)
        for folder in (self.etc, self.backups, self.world / "run"):
            for path in (folder, *folder.glob("*")):
                if path.exists() and path.name not in ("certificate", "push"):
                    need(not stat.S_IMODE(path.stat().st_mode) & 0o077, "others can read", path)
        log = self.world / "log.txt"
        need(not log.exists() or not log.stat().st_mode & 0o077, "others can read the log")

    def now(self):
        """The release and the data that the machine should be running."""
        lines = dict(line.split("=") for line in (self.etc / "state").read_text().splitlines())
        need(len(lines) == 4, "the file that says what runs is damaged")
        return lines["RELEASE"], lines["RUSTERISK_DATA"], lines["PREVIOUS_RELEASE"], lines["PREVIOUS_DATA"]

    def database(self, data):
        return (self.world / "volumes" / data / "server-data/rusterisk.db").read_text().strip()

    def need_running(self):
        release, data, *_ = self.now()
        for service in SERVICES:
            path = self.world / "containers" / service
            has = path.read_text().strip() if path.exists() else "nothing"
            need(has == f"{release} {data} running", f"{service} is {has}, not {release} {data} running")
        need((self.world / "volumes" / data / "server-data/totp-key").exists() or "new" in self.database(data),
             "a part of the data is missing")
        return release, data

    def need_tidy(self):
        _, data, _, previous = self.now()
        sets = {path.parent.name for path in (self.world / "volumes").glob("*/*")}
        need(sets <= {data, previous}, "data left behind:", sets)
        need(not list(self.backups.glob("*.partial")), "a part of a backup is left behind")
        need(len(list(self.backups.glob("*.age"))) <= 7, "too many backups are left")
        need(not (self.etc / "restored").exists(), "the settings of the backup are left behind")
        need(not list((self.world / "once").iterdir()), "a container is left behind")
        need(not list((self.world / "volumes").glob("*/server-data/snapshot")), "a copy of the database is left behind")

    def make_backup(self):
        """A backup from another day, as the command makes it."""
        need(self.run("backup") == 0, self.said)
        file = max(self.backups.glob("*.age"))
        file = file.rename(self.world / "saved.age")
        for path in (self.world / "volumes" / OLD).glob("*/*"):
            if path.is_file():
                path.write_text(path.read_text().replace("today", "after the backup"))
        return file


# --- Stopping each command after every step ---

class Case:
    """One command. `before` gets the machine ready. `after` is told whether it was finished."""
    release = None
    changes_state = False

    def before(self, machine): machine.installed()
    def command(self, machine): raise NotImplementedError
    def after(self, machine, finished): pass

    def run(self, machine, **stop):
        return machine.run(*self.command(machine), release=self.release, **stop)


class Start(Case):
    def before(self, machine):
        machine.installed()
        for service in SERVICES:
            (machine.world / "containers" / service).unlink()

    def command(self, machine): return ["start"]


class Install(Case):
    release = "0.1.0"
    changes_state = True

    def command(self, machine): return ["install"]
    def before(self, machine): pass

    def after(self, machine, finished):
        if finished:
            for unit in ("rusterisk.service", "rusterisk-backup.service", "rusterisk-backup.timer"):
                need((machine.world / "units" / unit).read_text(), unit, "is empty")
            need((machine.world / "sbin/rusterisk").stat().st_mode & 0o777 == 0o755, "nobody can run it")
            need({path.name for path in (machine.world / "enabled").iterdir()}
                 == {"rusterisk.service", "rusterisk-backup.timer"}, "not every unit is enabled")
            need((machine.etc / "certificate").stat().st_mode & 0o777 == 0o755, "the proxy cannot open its folder")
            need("RUSTERISK_NAME=\n" in (machine.etc / "site.env").read_text(), "no settings to fill in")


class Backup(Case):
    def before(self, machine):
        machine.installed(backups=7)

    def command(self, machine): return ["backup"]

    def after(self, machine, finished):
        files = sorted(machine.backups.glob("*.age"))
        whole = [file for file in files if file.read_text().startswith(("older", f"for {PUBLIC}"))]
        need(whole == files, "a file that looks like a backup is not one")
        new = [file for file in files if "-05-04-" in file.name]
        need(len(new) >= 1 or len(files) == 7, "an old backup is gone, and there is no new one")
        need(len(files) >= 7, "too few backups are left")
        if finished:
            need(new, "there is no new backup")
            need(new[-1].read_text().endswith("END\n"), "the backup is cut off")


class Update(Case):
    release = "0.2.0"
    changes_state = True

    def before(self, machine): machine.installed(previous=True)
    def command(self, machine): return ["update"]

    def after(self, machine, finished):
        release, data, old_release, old_data = machine.now()
        if release == "0.2.0":
            need(machine.database(data) == "v2 today", "the new release has", machine.database(data))
            need((old_release, old_data) == ("0.1.0", OLD), "there is no way back")
        else:
            need(not finished, "the old release runs")
            need((data, old_data) == (OLD, OLDER), "the old release has other data")
        need(machine.database(OLD) == "v1 today", "the old data has changed")


class Restore(Case):
    changes_state = True

    def before(self, machine):
        machine.installed(previous=True)
        self.file = machine.make_backup()
        machine.input = f"{SECRET}\nyes\n"

    def command(self, machine): return ["restore", machine.world / "saved.age"]

    def after(self, machine, finished):
        _, data, _, old_data = machine.now()
        if data == OLD:
            need(not finished, "nothing was restored")
            need(old_data == OLDER, "the state before is lost")
        else:
            need(machine.database(data) == "v1 today", "restored", machine.database(data))
            need((machine.world / "volumes" / data / "voicemail/message").read_text() == "of v1 today\n", "wrong message")
            need(old_data == OLD, "there is no way back")
        need(machine.database(OLD) == "v1 after the backup", "the data before has changed")
        need((machine.etc / "site.env").read_text() == SETTINGS, "the settings have changed")


class RestoreOnEmptyMachine(Case):
    """After a fire: a new machine, with nothing but the backup and the key."""
    changes_state = True

    def before(self, machine):
        machine.installed()
        for name in ("certificate", "push"):
            (machine.etc / name / "key").write_text(name)
        machine.make_backup()
        for name in ("etc", "backups", "volumes", "containers", "images", "enabled", "units"):
            shutil.rmtree(machine.world / name)
            (machine.world / name).mkdir()
        machine.etc.rmdir()
        machine.backups.rmdir()
        (machine.world / "durable-state").unlink()
        need(machine.run("install", release="0.1.0") == 0, machine.said)
        machine.input = f"{SECRET}\nyes\n"

    def command(self, machine): return ["restore", machine.world / "saved.age"]

    def after(self, machine, finished):
        if finished:
            need(machine.database(machine.now()[1]) == "v1 today", "not restored")
            need((machine.etc / "site.env").read_text() == SETTINGS, "without the settings")
            need((machine.etc / "backup.pub").read_text() == PUBLIC + "\n", "there will be no backups")
            for name in ("certificate", "push"):
                need((machine.etc / name / "key").read_text() == name, "without the keys")


class Back(Case):
    changes_state = True

    def before(self, machine):
        machine.installed()
        need(machine.run("update", release="0.2.0") == 0, machine.said)
        self.new = machine.now()

    def command(self, machine): return ["back"]

    def after(self, machine, finished):
        release, data, *other = machine.now()
        need(machine.database(OLD) == "v1 today", "the old data has changed")
        if (release, data) == ("0.1.0", OLD):
            need(tuple(other) == self.new[:2], "there is no way to return")
        else:
            need(not finished and machine.now() == self.new, "it went somewhere else")


CASES = {"start": Start, "install": Install, "backup": Backup, "update": Update, "restore": Restore,
         "restore on an empty machine": RestoreOnEmptyMachine, "back": Back}
DOOMS = {
    "Ctrl-C": "INT", "a lost connection": "HUP", "its output is cut off": "PIPE", "shutting down": "TERM",
    "a power cut": "KILL", "a power cut that loses what was not saved": "KILL", "a failure": "fail",
}


def copy(template, folder):
    """The same machine somewhere else. The scripts have its folder in them."""
    shutil.copytree(template.world, folder, symlinks=True)
    for path in (*folder.glob("opt/*/*"), *folder.glob("opt/*/host/*"), *folder.glob("sbin/*"), *folder.glob("units/*")):
        if path.is_file():
            path.write_bytes(path.read_bytes().replace(str(template.world).encode(), str(folder).encode()))
    machine = Machine(folder)
    machine.input = template.input
    # What was there before counts as saved. The numbers of the files are new.
    inodes = (path.stat().st_ino for path in folder.rglob("*") if path.is_file())
    (folder / "durable").write_text("".join(f"{inode}\n" for inode in inodes))
    return machine


def stop_once(case, template, step, doom):
    """Runs a command that is stopped at one step, and then all that has to work after that."""
    with tempfile.TemporaryDirectory(dir=template.world.parent) as folder:
        machine = copy(template, Path(folder) / "m")
        installed = (machine.etc / "state").exists()
        before = installed and machine.now()
        was_running = (machine.world / "containers/asterisk").exists()
        code = case.run(machine, step=step, doom=DOOMS[doom])
        steps = machine.steps()
        if len(steps) < step:
            return
        try:
            if DOOMS[doom] == "KILL":
                need(code == -signal.SIGKILL, "it was not killed, but ended with", code)
                machine.power_cut(lost="loses" in doom)
            elif DOOMS[doom] in ("INT", "HUP", "TERM"):
                need(code == 128 + getattr(signal, "SIG" + DOOMS[doom]), "it ended with", code)
            if was_running and DOOMS[doom] != "KILL":
                machine.need_running()      # at once, not only when the machine starts again
            if code == 0:
                case.after(machine, finished=True)
            installed = (machine.etc / "state").exists()
            has_settings = "NAME=pbx" in machine.settings()
            if installed and has_settings:
                need(machine.run("start") == 0, "it does not start")
                machine.need_running()
            case.after(machine, finished=False)
            if installed and machine.now() != before:
                need(case.changes_state, "it changed what runs")
                # Done. What it had no time to clear away goes with the next backup.
                need(not has_settings or machine.run("backup") == 0, "no backup is possible")
            else:
                need(case.run(machine) == 0, "it does not work the second time")
            case.after(machine, finished=True)
            if has_settings:
                machine.need_running()
                machine.need_tidy()
        except (Wrong, OSError) as error:
            raise Wrong(f"after {doom} at step {steps[step - 1]!r}: {error}\n{machine.said}") from None


def stop_everywhere(name, folder, pool):
    """Yields what is wrong with a command, or None, for each step and each way to stop it."""
    case = CASES[name]()
    template = Machine(folder / name.replace(" ", "-"))
    template.build()
    case.before(template)
    trial = copy(template, folder / "trial")
    need(case.run(trial) == 0, trial.said)
    case.after(trial, finished=True)
    trial.need_tidy()
    steps = len(trial.steps())
    shutil.rmtree(folder / "trial")
    print(f"{name}: {steps} steps", flush=True)
    jobs = [pool.submit(stop_once, case, template, step, doom) for doom in DOOMS for step in range(1, steps + 1)]
    for job in jobs:
        try:
            job.result()
            yield None
        except Wrong as error:
            yield f"{name} {error}"


# --- Everything else that matters ---

TESTS = {}


def test(function):
    TESTS[function.__name__.replace("_", " ")] = function


@test
def says_that_calls_end_and_asks_before_anything_stops(machine):
    machine.installed(previous=True)
    file = machine.make_backup()
    for command, release in ((["update"], "0.2.0"), (["back"], None), (["restore", file], None)):
        before = machine.now()
        machine.input = f"{SECRET}\nno\n" if command[0] == "restore" else "no\n"
        need(machine.run(*command, release=release) == 1, command[0], "does not take no for an answer")
        need("ALL CALLS END NOW, and no phone works for about " in machine.said, command[0], "does not say that calls end")
        need(not [step for step in machine.steps() if "stop" in step], command[0], "stopped something before it asked")
        need(machine.now() == before, command[0], "changed something")
        machine.need_running()


@test
def nothing_changes_when_the_disk_is_too_full(machine):
    machine.installed(previous=True, backups=7)
    file = machine.make_backup()
    machine.write("free", 2097152 + 500)
    machine.input = f"{SECRET}\nyes\n"
    with open(file, "a") as backup:
        backup.write("x" * 1_000_000)
    for command, release in ((["update"], "0.2.0"), (["backup"], None), (["restore", file], None)):
        files = sorted(machine.backups.iterdir())
        need(machine.run(*command, release=release) == 1, command[0], "goes on")
        need("Not enough free disk space" in machine.said, command[0], "says", machine.said)
        need(sorted(machine.backups.iterdir()) == files, command[0], "changed the backups")
        need(machine.now()[:2] == ("0.1.0", OLD), command[0], "changed something")
        machine.need_running()


@test
def a_backup_cannot_fill_the_disk_even_if_it_grows(machine):
    machine.installed(backups=7)
    machine.write("used", 1)
    machine.write("free", 2097152 + 1000)
    (machine.world / "volumes" / OLD / "voicemail/message").write_bytes(os.urandom(3_000_000))
    need(machine.run("backup") == 1, "it goes on")
    need(len(list(machine.backups.iterdir())) == 7, "it left something behind, or deleted something")


@test
def a_backup_that_does_not_arrive_whole_is_not_kept(machine):
    machine.installed(backups=7)
    machine.write("cut", "")
    need(machine.run("backup") == 1, "it does not notice")
    need(len(list(machine.backups.iterdir())) == 7, "it left something behind, or deleted something")


@test
def a_new_backup_stays_even_if_the_clock_is_wrong(machine):
    machine.installed()
    for year in range(2027, 2034):
        machine.write(f"backups/rusterisk-{year}-01-01-031500.tar.age", "older")
    need(machine.run("backup") == 0, machine.said)
    need(list(machine.backups.glob("rusterisk-2026-05-04-*.age")), "it deleted the new one")
    need(len(list(machine.backups.iterdir())) == 7, "not seven")


@test
def a_backup_works_while_the_server_is_down(machine):
    machine.installed()
    (machine.world / "containers/server").unlink()
    need(machine.run("backup") == 0, machine.said)


@test
def without_a_key_there_is_no_backup(machine):
    machine.installed()
    (machine.etc / "backup.pub").unlink()
    need(machine.run("backup") == 1 and "rusterisk backup-key" in machine.said, machine.said)


@test
def a_wrong_key_or_a_damaged_backup_changes_nothing(machine):
    machine.installed()
    file = machine.make_backup()
    whole = file.read_text()
    for key, text in (("AGE-SECRET-KEY-1OTHER", whole), (SECRET, whole[:-20]), (SECRET, "nonsense\n"), ("", whole)):
        file.write_text(text)
        machine.input = f"{key}\nyes\n"
        need(machine.run("restore", file) == 1, "it goes on")
        need("Nothing was changed" in machine.said, machine.said)
        need(machine.now()[:2] == ("0.1.0", OLD), "it changed something")
        machine.need_running()
    need(machine.run("restore", "/nowhere") == 1 and "Say which backup" in machine.said, machine.said)


@test
def an_old_release_does_not_take_newer_data(machine):
    machine.installed()
    file = machine.make_backup()
    lines = file.read_text().splitlines()
    (machine.world / "volumes" / OLD / "server-data/rusterisk.db").write_text("v2 newer\n")
    for service in SERVICES:
        machine.write(f"containers/{service}", f"0.1.0 {OLD} running")
    file = machine.make_backup()
    machine.input = f"{SECRET}\nyes\n"
    need(machine.run("restore", file) == 1 and "cannot use the database" in machine.said, machine.said, lines[0])


@test
def a_release_that_cannot_use_the_data_is_never_started(machine):
    machine.installed()
    machine.write("refuses-0.2.0", "")
    need(machine.run("update", release="0.2.0") == 1 and "cannot use the data" in machine.said, machine.said)
    need(machine.now()[:2] == ("0.1.0", OLD), "it changed something")
    need("start asterisk" in machine.steps(), "the phones do not run again")


@test
def keys_that_an_empty_machine_has_already_are_not_replaced(machine):
    machine.installed()
    (machine.etc / "certificate/key.pem").write_text("of the old machine")
    file = machine.make_backup()
    machine.private("site.env", "RUSTERISK_NAME=\n")
    (machine.etc / "certificate/key.pem").write_text("of the new machine")
    machine.input = f"{SECRET}\nyes\n"
    need(machine.run("restore", file) == 0, machine.said)
    need((machine.etc / "certificate/key.pem").read_text() == "of the new machine", "the key was replaced")
    need(machine.settings() == SETTINGS, "it has no settings")


@test
def the_guide_explains_every_problem_and_its_commands_are_complete(_):
    guide = (ROOT / "docs/INSTALL.md").read_text()
    rows = [[part.strip(". ") for part in row.split("…")] for row in re.findall(r"^\| (?!`)([^|]+) \|", guide, re.M)]
    for text in re.findall(r'problem "(.*?[^\\])" [\\"]', (ROOT / "host/check.sh").read_text()):
        need(any(all(part in text for part in row) for row in rows), "the guide does not explain:", text)
    for block in re.findall("^ *```sh\n(.*?)```", guide, re.M | re.S):
        need(subprocess.run([SHELL, "-n"], input=block, text=True, check=False).returncode == 0, "not complete:", block)
    for command in re.findall("rusterisk/[^ \n]*/rusterisk\"? ([a-z-]+)|sudo rusterisk ([a-z-]+)", guide):
        need(f"\n  {''.join(command)} " in (ROOT / "rusterisk").read_text(), "there is no command", command)
    need(guide.splitlines()[2].startswith("**These phones cannot call emergency services."), "emergencies are not first")


@test
def a_release_that_does_not_start_gives_way_to_the_old_one(machine):
    machine.installed(previous=True)
    before = machine.now()
    machine.write("broken-0.2.0", "")
    need(machine.run("update", release="0.2.0") == 1, "it says that all is well")
    need(machine.now() == before, "it stayed")
    machine.need_running()
    need(machine.database(OLD) == "v1 today", "the old data has changed")


@test
def there_is_no_way_back_without_the_images_or_the_data(machine):
    machine.installed(previous=True)
    shutil.rmtree(machine.world / "volumes" / OLDER)
    need(machine.run("back") == 1 and "Nothing was changed" in machine.said, machine.said)
    machine.data(OLDER, "v1 last month")
    machine.state("0.1.0", OLD, "0.0.9", OLDER)
    need(machine.run("back") == 1 and "Nothing was changed" in machine.said, machine.said)
    machine.unpack("0.0.9")
    need(machine.run("back") == 1 and "Nothing was changed" in machine.said, machine.said)
    machine.need_running()


@test
def a_damaged_state_stops_everything_and_deletes_nothing(machine):
    machine.installed(previous=True, backups=1)
    data = sorted((machine.world / "volumes").iterdir())
    for text in ("", "RELEASE=0.1.0\n", "RELEASE=0.1.0\nRUSTERISK_DATA=\n", "RELEASE=0.1.0\nRUSTERISK_DATA=../x\n"):
        machine.private("state", text)
        for command, release in ((["start"], "0.1.0"), (["backup"], "0.1.0"), (["update"], "0.2.0"), (["back"], "0.1.0")):
            need(machine.run(*command, release=release) == 1, command[0], "goes on")
            need("is damaged" in machine.said, machine.said)
    need(sorted((machine.world / "volumes").iterdir()) == data, "data was deleted")


@test
def only_one_command_runs_at_a_time(machine):
    machine.installed()
    machine.write("locked", "")
    for command in ("start", "backup", "back", "backup-key"):
        need(machine.run(command) == 1 and "Another rusterisk command" in machine.said, machine.said)
        need(not [step for step in machine.steps() if "mkdir" not in step], command, "did something")


@test
def install_refuses_what_is_not_safe(machine):
    script = machine.world / "opt/0.1.0/host/rusterisk"
    script.chmod(0o775)
    need(machine.run("install", release="0.1.0") == 1 and "only root may change it" in machine.said, machine.said)
    script.chmod(0o755)
    machine.write("docker-version", "27.5.1")
    need(machine.run("install", release="0.1.0") == 1 and "Docker Engine 28" in machine.said, machine.said)
    machine.write("docker-version", "29.0.0")
    machine.write("free", 5_000_000)
    need(machine.run("install", release="0.1.0") == 1 and "Not enough free disk space" in machine.said, machine.said)
    machine.write("free", 100_000_000)
    need(machine.run("install", release="0.1.0") == 0, machine.said)
    need(machine.run("install", release="0.1.0") == 1 and "installed already" in machine.said, machine.said)
    need(machine.run("start") == 1 and "fill in RUSTERISK_NAME" in machine.said, machine.said)
    need(machine.run("update", release="0.1.0") == 1 and "runs already" in machine.said, machine.said)


@test
def ready_made_images_are_fetched_and_not_built(machine):
    machine.installed()
    (machine.world / "opt/0.2.0/images.env").write_text("RUSTERISK_SERVER_IMAGE=example/server@sha256:0\n")
    need(machine.run("update", release="0.2.0") == 0, machine.said)
    need(not [step for step in machine.steps() if "build " in step], "it built them")


# As nginx writes them.
ISSUED = '2026/12/24 06:00:00 [info] 7#7: certificate issued, renewal scheduled at 2027-02-10, acme certificate "x"\n'
REFUSED = '2026/12/24 06:00:00 [error] 7#7: CAA record forbids it while updating certificate, acme certificate "x"\n'


def problems(machine):
    machine.run("check")
    return re.findall("^PROBLEM: (.*)$", machine.said, re.M)


@test
def check_is_content_with_a_good_machine(machine):
    machine.installed()
    need(machine.run("backup") == 0, machine.said)
    need(machine.run("check") == 0, machine.said)
    need("Everything that this machine can check is right." in machine.said, machine.said)


@test
def check_names_each_problem_and_what_to_do(machine):
    machine.installed()
    need(machine.run("backup") == 0, machine.said)
    backup = next(machine.backups.glob("*.age"))
    world = machine.world
    public = "3: eth1 inet 203.0.113.10/24 scope global eth1"
    for change, undo, words in (
        (lambda: machine.write("docker-version", "27.0.0"), lambda: machine.write("docker-version", "28.0.0"), "Docker is too old"),
        (lambda: machine.write("clock-set", "no"), lambda: machine.write("clock-set", "yes"), "clock does not set itself"),
        (lambda: machine.write("conf/br-1/route_localnet", 1), lambda: machine.write("conf/br-1/route_localnet", 0), "control port"),
        (lambda: machine.write("addresses", public), lambda: machine.write("ufw", "Status: active"), "without a firewall"),
        (lambda: machine.write("routes", "172.16.0.0/12 dev tun0"), lambda: machine.write("routes", "default dev eth0"), "same addresses"),
        (lambda: (world / "enabled/rusterisk.service").unlink(), lambda: machine.write("enabled/rusterisk.service", ""), "rusterisk.service does not start"),
        (lambda: (world / "containers/relay").unlink(), lambda: machine.write("containers/relay", f"0.1.0 {OLD} running"), '"relay" does not run'),
        (lambda: machine.write("log-asterisk", "entrypoint: ERROR: SIP_PERMIT is not valid"), lambda: machine.write("log-asterisk", "fine"), "SIP_PERMIT is not valid"),
        (lambda: machine.write("log-proxy", ISSUED + REFUSED), lambda: machine.write("log-proxy", REFUSED + ISSUED),
         "The certificate is not renewed: CAA record forbids it. The one in use is valid until Mar 10 06:00:00 2027 GMT."),
        (lambda: (machine.write("log-proxy", REFUSED), (world / "certificate").unlink()),
         lambda: (machine.write("log-proxy", ISSUED), machine.write("certificate", "notAfter=x")), "There is no certificate yet: CAA record forbids it."),
        (lambda: machine.write("no-pages", ""), lambda: (world / "no-pages").unlink(), "web pages do not answer"),
        (lambda: os.utime(backup, (1, 1)), lambda: os.utime(backup), "older than two days"),
        (lambda: (machine.etc / "backup.pub").rename(world / "aside"), lambda: (world / "aside").rename(machine.etc / "backup.pub"), "no backups"),
    ):
        change()
        found = problems(machine)
        need(len(found) == 1 and words in found[0], "wanted", words, "and got", machine.said)
        need(re.search(r"^  To do: \S", machine.said, re.M), "it does not say what to do")
        need("Not everything is right" in machine.said, machine.said)
        undo()
        need(problems(machine) == [], "it does not go away:", machine.said)
    # The part that does not run says why, so there is one problem and not three.
    (world / "containers/proxy").unlink()
    machine.write("log-proxy", "entrypoint: ERROR: user 10003 cannot read key.pem")
    need(problems(machine) == ['The part "proxy" says: user 10003 cannot read key.pem'], machine.said)
    machine.write("containers/proxy", f"0.1.0 {OLD} running")
    machine.write("log-proxy", "")
    machine.write("server-check", "PROBLEM: something that only the server can see")
    need(machine.run("check") == 1 and "only the server can see" in machine.said, machine.said)


@test
def start_asks_only_a_person_and_only_if_something_runs(machine):
    machine.installed()
    need(machine.run("start") == 0 and "yes" not in machine.said, machine.said)
    need(machine.run_in_terminal("start", answers=[("yes", "no")]) == 1, machine.said)
    need("ALL CALLS END NOW" in machine.said, machine.said)
    # The proxy waits longer and longer before it asks for a certificate again. This makes it ask now.
    need(machine.run_in_terminal("start", answers=[("yes", "yes")]) == 0, machine.said)
    need(machine.steps()[-1] == "restart proxy", machine.steps())
    need(not [step for step in machine.steps() if "stop" in step or "remove" in step], "more than the proxy stopped")
    for service in SERVICES:
        (machine.world / "containers" / service).unlink()
    need(machine.run_in_terminal("start") == 0, machine.said)
    need("restart" not in " ".join(machine.steps()), "it restarted a proxy that had only just started")
    machine.need_running()


KEY_ANSWERS = [("Type yes", "yes"), ("paste it here: ", SECRET)]


@test
def the_backup_key_is_shown_once_and_only_its_public_half_stays(machine):
    machine.installed()
    (machine.etc / "backup.pub").unlink()
    need(machine.run("backup-key") == 1 and "in a terminal" in machine.said, machine.said)
    need(machine.run_in_terminal("backup-key", answers=[("Type yes", "yes"), ("paste it here: ", "AGE-SECRET-KEY-1OTHER")]) == 1)
    need("different key" in machine.said and not (machine.etc / "backup.pub").exists(), "it takes another key")
    need(machine.run_in_terminal("backup-key", answers=KEY_ANSWERS) == 0, machine.said)
    need(machine.said.count(SECRET) == 1, "the key is on the screen more than once")
    after = machine.said.split(SECRET)[1]
    need("\x1b[2J\x1b[3J" in after, "the key stays on the screen")
    need((machine.etc / "backup.pub").read_text() == PUBLIC + "\n", "the wrong half was saved")
    machine.check_secrets()
    # Another one, and a stop at every step. The old one or the new one is there each time.
    for doom in ("INT", "TERM", "KILL", "fail"):
        for step in range(1, len(machine.steps()) + 3):
            code = machine.run_in_terminal("backup-key", answers=KEY_ANSWERS, step=step, doom=doom)
            need(machine.echo or doom == "KILL", "after", doom, "at", step, "nobody sees what they type")
            need(doom not in ("INT", "TERM") or len(machine.steps()) < step or code > 128, "it ended with", code)
            need((machine.etc / "backup.pub").read_text() == PUBLIC + "\n", "the key is lost")
            machine.check_secrets()
            machine.need_running()


@test
def the_key_for_a_restore_is_not_shown(machine):
    machine.installed()
    file = machine.make_backup()
    code = machine.run_in_terminal("restore", file, answers=[("not shown: ", SECRET), ("Type yes", "yes")])
    need(code == 0 and SECRET not in machine.said and machine.echo, code, machine.said)
    for step in range(1, 12):
        machine.run_in_terminal("restore", file, answers=[("not shown: ", SECRET)], step=step, doom="INT")
        need(machine.echo, "nobody sees what they type after Ctrl-C at step", step)


def main():
    os.umask(0o077)
    wanted = " ".join(sys.argv[1:])
    failed, done = [], 0
    with tempfile.TemporaryDirectory() as folder, concurrent.futures.ThreadPoolExecutor(WORKERS) as pool:
        folder = Path(folder).resolve()
        for name, function in TESTS.items():
            if wanted not in name:
                continue
            machine = Machine(folder / f"test-{done}")
            machine.build()
            done += 1
            try:
                function(machine)
                print("ok    ", name, flush=True)
            except Wrong as error:
                failed.append(f"{name}: {error}")
        for name in CASES:
            if wanted not in name:
                continue
            for wrong in stop_everywhere(name, folder, pool):
                done += 1
                failed += [wrong] if wrong else []
    for wrong in failed[:10]:
        print("FAILED", wrong)
    print(f"{done} tests, {len(failed)} failed")
    sys.exit(bool(failed or not done))


if __name__ == "__main__":
    main()
