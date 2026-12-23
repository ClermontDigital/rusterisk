"""Checks of the production setup. tests/production.sh runs this in the box.

It runs in the network namespace "internet", and visits "office". See boot.sh.
Every check prints a line that starts with PASS or FAIL.
"""

import asyncio
import collections
import contextlib
import glob
import http.client
import ipaddress
import json
import os
import re
import resource
import secrets
import signal
import socket
import ssl
import subprocess
import sys
import tempfile
import threading
import time
import traceback

sys.path.insert(0, "/box")
from calltest import audio, softphone  # noqa: E402

NAME = "pbx.test"
PUBLIC, OFFICE, V6, BRIDGE = "203.0.113.10", "192.168.50.10", "2001:db8:50::10", "172.30.77.1"
PROXY, SERVER = "172.30.77.2", "172.30.77.3"
HTTPS, TLS_CLIENT = 443, ("127.0.0.1", 9443)  # socat listens there and adds TLS
# Where people on the internet are. The first does everything that one can do. The
# next eight have as many phones as there may be, and the last three are strangers.
PEOPLE = ["203.0.113.20"] + [f"203.0.113.{n}" for n in range(101, 112)]
HOME_V6, SAME_CUSTOMER, OTHER_CUSTOMER = "2001:db8:50::20", "2001:db8:50:0:1:2:3:4", "2001:db8:50:1::1"
A, B = audio.TONE_A, audio.TONE_B
# The limits in proxy/nginx.conf and entrypoint.sh.
PHONES_PER_ADDRESS, PHONES, PAGES_PER_ADDRESS = 100, 800, 32

RELEASE = "/opt/rusterisk"
ROOTS = "/site/roots.pem"
STATE = "/site/state.json"
# SIP messages, and what the phone says about its sound and about errors.
LOG_LINES = r"""sed 's/\x1b\[[0-9;]*m//g' "$1" | tr -d '\r' | grep -aiE \
    '^(SIP/2.0 |[A-Z]+ sips?:|CSeq:|Contact:|call:|audio:|ice:|dtls|stream:|ua:)|error|warning|fail|refused|in use' | tail -n 50"""

failed = []
# Logins of the phones, and "secret": what must never be in a log.
site = {"secret": []}


def check(name, work):
    try:
        print("PASS ", name, "-", work() or "ok", flush=True)
    except (AssertionError, softphone.PhoneError) as error:
        failed.append(name)
        print("FAIL ", name, "-", error, flush=True)
    except Exception as error:
        failed.append(name)
        where = traceback.extract_tb(error.__traceback__)[-1]
        print("FAIL ", name, "-", repr(error), f"in {where.name}, line {where.lineno}", flush=True)


def need(true, why):
    if not true:
        raise AssertionError(why)


def until(limit, work, pause=1.0):
    """Try again until it works. After the limit, fail with the last error."""
    end = time.monotonic() + limit
    while True:
        try:
            return work()
        except Exception:
            if time.monotonic() > end:
                raise
            time.sleep(pause)


@contextlib.contextmanager
def inside(network):
    """Do something from the office, or the internet. Programs and connections started there stay there."""
    here = os.open("/proc/thread-self/ns/net", os.O_RDONLY)
    there = os.open(f"/run/netns/{network}", os.O_RDONLY)
    try:
        os.setns(there, os.CLONE_NEWNET)
        yield
    finally:
        os.setns(here, os.CLONE_NEWNET)
        os.close(here)
        os.close(there)


def network_of(host):
    """Where to try an address from. The office is told how to reach Docker's network."""
    return "internet" if host in (PUBLIC, V6) else "office"


def run(*words, **variables):
    done = subprocess.run(words, capture_output=True, text=True, timeout=120, env=os.environ | variables)
    return done.stdout or done.stderr


def compose(*words, **variables):
    return run("/site/compose", *words, **variables)


def container(service, what):
    """One value from "docker inspect"."""
    return run("docker", "inspect", "-f", f"{{{{{what}}}}}", compose("ps", "-aq", service).strip()).strip()


# --- What the files say ---


def compose_file():
    """compose.production.yaml as Compose reads it, with no more than it asks for."""
    text = run("docker", "compose", "-f", f"{RELEASE}/compose.production.yaml", "--env-file", "/dev/null",
               "--profile", "tools", "config", "--format", "json", RUSTERISK_NAME=NAME, RUSTERISK_TIMEZONE="UTC",
               RUSTERISK_EXTERNAL_ADDRESS="", RUSTERISK_DATA="x")
    return json.loads(text)["services"]


def hardened():
    services = compose_file()
    need({"proxy", "relay", "server", "asterisk"} <= set(services), f"there are only {set(services)}")
    for name, service in services.items():
        tool = service.get("profiles") == ["tools"]
        need(service.get("read_only") is True, f"{name} can write to its own files")
        need(service.get("cap_drop") == ["ALL"], f"{name} keeps capabilities")
        need(tool or not service.get("cap_add"), f"{name} gets {service.get('cap_add')}")
        need(service.get("security_opt") == ["no-new-privileges:true"], f"{name}: {service.get('security_opt')}")
        need(tool or not service.get("user", "0").startswith("0"), f"{name} runs as root")
        need(not tool or service.get("network_mode") == "none", f"{name} has a network")
        need(not service.get("privileged") and not service.get("devices"), f"{name} is privileged")
        need(not {"pid", "ipc", "userns_mode"} & set(service), f"{name} shares more than the network with the host")
        need(int(service.get("mem_limit", 0)) > 0 and service.get("pids_limit", 0) > 0, f"{name} has no limits")
        # Compose leaves out a zero here. "confined" looks at the real limit.
        need(service.get("ulimits", {}).get("core") in (0, {}, {"soft": 0, "hard": 0}), f"{name} can dump its memory")
        need("max-size" in service.get("logging", {}).get("options", {}), f"the log of {name} can fill the disk")
        need(service.get("restart") == ("no" if tool else "always"), f"{name}: restart {service.get('restart')}")
        for mount in service.get("volumes", []):
            need("docker.sock" not in mount.get("source", ""), f"{name} can control Docker")
    on_host = {name for name, service in services.items() if service.get("network_mode") == "host"}
    need(on_host == {"relay", "asterisk"}, f"on the host's network: {on_host}")
    ports = {name: [f"{p['published']}:{p['target']}" for p in service["ports"]]
             for name, service in services.items() if service.get("ports")}
    need(ports == {"proxy": ["443:8443"]}, f"published ports: {ports}")
    return ", ".join(sorted(services))


def confined():
    """What the kernel says about the processes, whatever the files say."""
    for name in ("proxy", "relay", "server", "asterisk"):
        process = f"/proc/{container(name, '.State.Pid')}"
        with open(f"{process}/status") as f:
            status = dict(line.rstrip().split(":\t", 1) for line in f if ":\t" in line)
        with open(f"{process}/limits") as f:
            need(re.search(r"(?m)^Max core file size +0 +0 ", f.read()), f"{name} can dump its memory")
        for what, wanted in (("CapEff", "0" * 16), ("CapPrm", "0" * 16), ("CapBnd", "0" * 16),
                             ("NoNewPrivs", "1"), ("Seccomp", "2")):
            need(status[what] == wanted, f"{name} has {what} {status[what]}, not {wanted}")
        need("0" not in status["Uid"].split(), f"{name} runs as root")


def outside_images():
    """Every image that is not made here is named by digest."""
    found = 0
    for path in sorted(glob.glob(f"{RELEASE}/*/Dockerfile")):
        with open(path) as f:
            text = f.read()
        values = dict(re.findall(r"(?m)^ARG +(\w+)=(\S+)", text))
        stages = set(re.findall(r"(?mi)^FROM +\S+ +AS +(\S+)", text))
        used = re.findall(r"(?mi)^FROM +(\S+)|--from=(\S+)|--mount=\S*\bfrom=([^,\s]+)|^# *syntax=(\S+)", text)
        need(used, f"{path} uses no image, so this check does not understand it")
        for image in (next(filter(None, names)) for names in used):
            image = re.sub(r"\$\{?(\w+)\}?", lambda name: values[name[1]], image)
            if image not in stages:
                need(re.search(r"@sha256:[0-9a-f]{64}$", image), f"{path} uses {image}, without a digest")
                found += 1
    for name, service in compose_file().items():
        ours = "build" in service and service["image"].startswith("localhost/")
        need(ours or "@sha256:" in service["image"], f"{name} uses {service['image']}")
    return f"{found} of them"


# --- TLS ---


def authority():
    """Trust the authority in the box. It makes a new root at every start."""
    context = ssl.create_default_context(cafile="/site/authority.crt")
    link = http.client.HTTPSConnection("203.0.113.20", 4001, timeout=5, context=context)
    link.request("GET", "/roots/0")
    root = link.getresponse().read().decode()
    need("BEGIN CERTIFICATE" in root, f"the authority has no root: {root[:80]}")
    with open(ROOTS, "a") as f:
        f.write(root)


def trusted(*more):
    """What a browser or the app does: check the name and who signed."""
    context = ssl.create_default_context(cafile=ROOTS)
    context.verify_flags &= ~ssl.VERIFY_X509_STRICT  # the authority in the box is not that tidy
    for file in more:
        context.load_verify_locations(file)
    return context


def tls(name=NAME, host=PUBLIC, source=None, context=None):
    source = (source or (HOME_V6 if ":" in host else PEOPLE[0]), 0)
    return (context or trusted()).wrap_socket(socket.create_connection((host, HTTPS), 5, source), server_hostname=name)


def current(context=None):
    with tls(context=context) as link:
        return link.getpeercert(True)


def certificate():
    authority()
    until(120, current)
    return "from the authority, by its name"


def other_names():
    careless = ssl.create_default_context()
    careless.check_hostname, careless.verify_mode = False, ssl.CERT_NONE
    for name in ("other.test", None):
        try:
            tls(name, context=careless).close()
        except ssl.SSLError as error:
            need("UNRECOGNIZED_NAME" in str(error).upper(), f"refused {name}, but because of {error}")
        else:
            raise AssertionError(f"a certificate was shown for the name {name}")
    for path in ("/", "/ws"):
        status = ask("GET", path, headers={"Host": "other.test"})[0]
        need(status == 421, f"{path} on the host other.test got {status}")
    need(ask("GET", "/")[0] == 200, "the right name does not work, so this shows nothing")


def own_certificate():
    """A site can bring its own. A wrong one stops the proxy, and says why."""
    folder = "/etc/rusterisk/certificate"
    for name in ("own", "other"):
        run("openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2", "-subj", f"/CN={NAME}",
            "-addext", f"subjectAltName=DNS:{NAME}", "-keyout", f"/site/{name}.key", "-out", f"/site/{name}.crt")
    # As in docs/INSTALL.md.
    run("install", "-m", "0444", "/site/own.crt", f"{folder}/fullchain.pem")
    run("install", "-o", "10003", "-m", "0400", "/site/own.key", f"{folder}/key.pem")
    with open("/site/own.crt") as f:
        ours = ssl.PEM_cert_to_DER_cert(f.read())
    trusting = trusted("/site/own.crt")
    try:
        said = compose("up", "--detach", "--no-build", "proxy", RUSTERISK_CERTIFICATE="own")
        need(until(20, lambda: current(trusting)) == ours, f"another certificate is shown. {said}")

        run("install", "-o", "10003", "-m", "0400", "/site/other.key", f"{folder}/key.pem")
        compose("restart", "proxy")
        until(20, lambda: need("do not belong together" in compose("logs", "--tail", "20", "proxy"),
                               "the log does not say that the key is wrong"))
        try:
            current(trusting)
        except OSError:
            pass
        else:
            raise AssertionError("the proxy runs with a wrong key")
    finally:
        # Also shows that the certificate from before is still in the volume.
        compose("up", "--detach", "--no-build", "proxy")
    until(20, current)


def renewal():
    link, answer = websocket()
    need(b" 101 " in answer, f"no WebSocket: {answer}")

    # SIP requests, because Asterisk drops a new connection that brings none for 32 s.
    def alive(when):
        link.sendall(frame(register(NAME, "WS", PEOPLE[0], 1)))
        answer = link.recv(4096)
        need(b"SIP/2.0 401 " in answer, f"the open WebSocket broke {when} the renewal: {answer[:40]}")

    first, began = current(), time.monotonic()
    while current() == first:
        # A certificate lasts 240 s, and a new one takes a few seconds.
        need(time.monotonic() < began + 270, "no new certificate")
        alive("before")
        time.sleep(5)
    alive("during")
    time.sleep(5)
    alive("after")
    link.close()
    return f"after {time.monotonic() - began:.0f} s"


# --- Web pages and the API ---


def ask(method, path, body=None, headers=None, source=None, host=PUBLIC, timeout=20):
    """One request through the proxy. Returns the status and the answer."""
    link = http.client.HTTPSConnection(NAME, timeout=timeout)
    link.sock = tls(host=host, source=source)
    link.sock.settimeout(timeout)
    try:
        link.request(method, path, None if body is None else json.dumps(body),
                     {"Content-Type": "application/json"} | (headers or {}))
        answer = link.getresponse()
        return answer.status, answer.read()
    finally:
        link.close()


def api(method, path, body=None, token=None, expect=200, **options):
    status, text = ask(method, path, body, {"Authorization": f"Bearer {token}"} if token else None, **options)
    need(status == expect, f"{method} {re.sub('[0-9a-f-]{36}', '...', path)} got {status}, not {expect}: {text[:200]}")
    return json.loads(text) if text else None


def secret(value):
    """Remember something that must be in no log."""
    site["secret"].append(value)
    return value


def admin(method, path, body=None, expect=200):
    return api(method, path, body, site["admin"], expect)


def connected():
    """The server reaches AMI, through the relay."""
    state = admin("GET", "/api/v1/status")["asterisk"]
    need(state == "connected", f"for the server, Asterisk is {state}")


def set_up():
    """What the administrator and a new mobile phone do."""
    site["admin"] = secret(until(60, admin_token))
    until(90, connected)
    for number, name in (("101", "Mobile"), ("102", "Front desk")):
        made = admin("POST", "/api/v1/extensions", {"number": number, "name": name}, 201)
        need(made["applied"], f"{number} was saved, but Asterisk does not know it")
        site[number] = made["device"]
        secret(made["device"]["password"])
    code = secret(admin("POST", "/api/v1/extensions/101/pairing", expect=201)["code"])
    paired = api("POST", "/api/v1/pair", {"code": code, "device_name": "Test phone", "platform": "ios"}, expect=201)
    need(paired["applied"], "the phone was paired, but Asterisk does not know it")
    need(paired["sip"]["ws_url"] == f"wss://{NAME}/ws", f"the app is told to use {paired['sip']['ws_url']}")
    site["mobile"] = paired["sip"]
    secret(paired["sip"]["password"])
    site["token"] = secret(paired["device_token"])
    api("PUT", "/api/v1/device/push", {"provider": "apns", "token": secret(secrets.token_hex(32)),
                                       "environment": "production"}, site["token"], 204)


def admin_token():
    token = compose("exec", "-T", "server", "cat", "/data/admin-token").strip()
    need(re.fullmatch(r"[\w-]{20,}", token), "there is no admin token")
    return token


def client_address():
    """The server sees who is asking, and not what they claim."""
    last = max((entry["id"] for entry in admin("GET", "/api/v1/audit")["entries"]), default=0)
    for host, wanted in ((PUBLIC, PEOPLE[0]), (V6, HOME_V6)):
        def recorded():
            # The server writes down one refusal a minute for each address.
            status = ask("POST", "/api/v1/pair", {"code": secret(secrets.token_urlsafe(16)), "device_name": "x",
                                                  "platform": "ios"},
                         {"X-Forwarded-For": "198.51.100.7", "Forwarded": "for=198.51.100.7"}, host=host)[0]
            need(status == 403, f"a wrong code got {status}")
            time.sleep(0.5)
            new = [entry for entry in admin("GET", "/api/v1/audit")["entries"] if entry["id"] > last]
            seen = {entry["address"] for entry in new if entry["refused"]}
            need(wanted in seen, f"the server saw {seen or 'nobody'}, not {wanted}")
            need("198.51.100.7" not in seen, "the server believes what a client claims")
        until(70, recorded, pause=9)


# --- The network ---


def is_open(host, port):
    try:
        with inside(network_of(host)):
            socket.create_connection((host, port), 1).close()
        return True
    except OSError:
        return False


def closed():
    until(60, connected)  # so AMI is in use, and could be open
    need(b" 101 " in websocket()[1], "nor does the WebSocket work, so this shows nothing")
    for host in (OFFICE, PUBLIC, BRIDGE, V6):
        need(is_open(host, HTTPS), f"{host} cannot be reached at all, so this shows nothing")
    for host in (OFFICE, PUBLIC, V6, BRIDGE, PROXY, SERVER):
        for port in (5038, 8088, 8080, 8081, 8443):
            need(not is_open(host, port), f"{host} port {port} is open")
    # And any port that nobody thought of. Sound uses UDP 10000 to 11999.
    for kind, wanted in (("t", {443}), ("u", {5060})):
        listed = run("nsenter", "-t", "1", "-n", "ss", f"-Hln{kind}").split("\n")
        local = [line.split()[3] for line in listed if line]
        ports = {int(address.rsplit(":", 1)[1]) for address in local
                 if not address.startswith(("127.", "[::1]"))}
        ports = {port for port in ports if kind == "t" or not 10000 <= port < 12000}
        need(ports == wanted, f"{'TCP' if kind == 't' else 'UDP'} ports that listen for everyone: {ports}")
    flags = compose("exec", "-T", "relay", "sh", "-c", "cat /proc/sys/net/ipv4/conf/*/route_localnet").split()
    need(flags and set(flags) == {"0"}, f"route_localnet: {flags}")


def relay():
    """Each side has its own socket and not the other's."""
    until(60, connected)
    for service, wanted in (("server", "ami"), ("proxy", "ws")):
        seen = compose("exec", "-T", service, "ls", "/sockets").split()
        need(seen == [wanted], f"{service} sees the sockets {seen}, not only {wanted}")
    for protocol, wanted in (("sip", b" 101 "), ("chat", b" 400 ")):
        link, answer = websocket(protocol)
        link.close()
        need(wanted in answer, f"a WebSocket for {protocol} got {answer}")


def relay_killed():
    """As in a crash. Nobody starts it again but Docker."""
    def process():
        pid = int(container("relay", ".State.Pid"))
        need(pid > 0, "the relay is not running")
        return pid

    before = process()
    os.kill(before, signal.SIGKILL)

    def back():
        need(process() != before, "the relay is still the old one")
        relay()
    until(20, back)


def udp(host, port, data=b"x"):
    """What comes back: an answer, "refused" if the port is not in use, or "silence"."""
    with inside(network_of(host)), socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as u:
        u.settimeout(3)
        u.connect((host, port))
        try:
            u.send(data(*u.getsockname()) if callable(data) else data)
            return u.recv(4096)
        except ConnectionRefusedError:
            return "refused"
        except TimeoutError:
            return "silence"


def register(host, transport, ip, port):
    """A request that anyone who may use SIP gets the answer 401 to."""
    tag = os.urandom(6).hex()
    return (f"REGISTER sip:{host} SIP/2.0\r\nVia: SIP/2.0/{transport} {ip}:{port};branch=z9hG4bK{tag};rport\r\n"
            f"Max-Forwards: 70\r\nFrom: <sip:x@{host}>;tag={tag}\r\nTo: <sip:x@{host}>\r\nCall-ID: {tag}\r\n"
            f"CSeq: 1 REGISTER\r\nContact: <sip:x@{ip}:{port}>\r\nContent-Length: 0\r\n\r\n").encode()


def sip(host):
    answer = udp(host, 5060, lambda ip, port: register(host, "UDP", ip, port))
    return answer if isinstance(answer, str) else answer.split()[1].decode()


def sip_only_private(firewall):
    office, public = sip(OFFICE), sip(PUBLIC)
    need(office == "401", f"the office is not asked for a password: {office}")
    if not firewall:
        need(public == "403", f"the internet gets {public}, not 403 from Asterisk")
        return "the internet gets 403"
    need(public == "silence", f"the internet gets {public} through the firewall")
    # Silence alone could also mean that the address does not work.
    open_port = udp(PUBLIC, 11999)
    need(open_port == "refused", f"an open UDP port gives {open_port}, so this shows nothing")
    return "the internet gets no answer"


# --- WebSockets ---


def hello(protocol="sip", path="/ws", more=""):
    return (f"GET {path} HTTP/1.1\r\nHost: {NAME}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n"
            "Sec-WebSocket-Key: MTIzNDU2Nzg5MDEyMzQ1Ng==\r\nSec-WebSocket-Version: 13\r\n"
            f"Sec-WebSocket-Protocol: {protocol}\r\n{more}\r\n").encode()


def frame(text):
    """What a client sends has to be masked. A mask of zeros changes nothing."""
    return b"\x81\xfe" + len(text).to_bytes(2) + bytes(4) + text


def websocket(protocol="sip", **options):
    link = tls()
    link.sendall(hello(protocol, **options))
    return link, link.recv(4096).split(b"\r\n")[0]


class Crowd:
    """Many phones at once, from several addresses."""

    def __init__(self):
        self.context = trusted()
        self.phones = []

    async def open(self, source):
        host = V6 if ":" in source else PUBLIC
        return await asyncio.wait_for(asyncio.open_connection(
            host, HTTPS, ssl=self.context, server_hostname=NAME, local_addr=(source, 0)), 20)

    async def phone(self, source):
        reader, writer = await self.open(source)
        writer.write(hello())
        head = await asyncio.wait_for(reader.readuntil(b"\r\n\r\n"), 20)
        status = int(head.split()[1])
        if status == 101:
            self.phones.append((reader, writer))
        else:
            writer.close()
        return status

    async def join(self, source, count):
        """How many of them were let in, and what the others were told."""
        got = await asyncio.gather(*(self.phone(source) for _ in range(count)))
        return dict(collections.Counter(got))

    async def answer(self, newest=0):
        """Every phone, or only the newest, still has a way to Asterisk and back."""
        turn = asyncio.Semaphore(100)  # not all in one moment, as they would not either

        async def talks(reader, writer):
            async with turn:
                writer.write(frame(register(NAME, "WS", PEOPLE[0], 1)))
                await asyncio.wait_for(reader.readuntil(b"SIP/2.0 401 "), 30)
        got = await asyncio.gather(*(talks(*phone) for phone in self.phones[-newest:]), return_exceptions=True)
        broken = [error for error in got if error]
        need(not broken, f"{len(broken)} of {len(got)} phones have no connection to Asterisk, such as {broken[:1]}")

    async def leave(self):
        for _, writer in self.phones:
            writer.transport.abort()
        self.phones = []
        await asyncio.sleep(2)


def crowd(work):
    async def with_crowd():
        people = Crowd()
        try:
            return await work(people)
        finally:
            await people.leave()
    return asyncio.run(with_crowd())


async def limit_per_address(people):
    limit = PHONES_PER_ADDRESS
    got = await people.join(PEOPLE[-2], limit)
    need(got == {101: limit}, f"{limit} phones of one address got {got}")
    # How many can connect in one moment is another limit. Give that one time.
    await asyncio.sleep(1)
    got = await people.join(PEOPLE[-2], 1)
    need(got == {429: 1}, f"one phone more got {got}")
    got = await people.join(PEOPLE[-3], 1)
    need(got == {101: 1}, f"a phone of another address got {got}")

    # An IPv6 customer has very many addresses, and counts once.
    first = await people.join(HOME_V6, limit - 40)
    second = await people.join(SAME_CUSTOMER, 60)
    other = await people.join(OTHER_CUSTOMER, 1)
    need(first == {101: limit - 40} and second == {101: 40, 429: 20},
         f"two addresses of one IPv6 customer got {first} and {second}")
    need(other == {101: 1}, f"another IPv6 customer got {other}")


async def full_house(people):
    """As many phones as there may be, and strangers who only take up room."""
    for source in PEOPLE[1:1 + PHONES // PHONES_PER_ADDRESS]:
        got = await people.join(source, PHONES_PER_ADDRESS)
        need(got == {101: PHONES_PER_ADDRESS}, f"with {len(people.phones)} phones, {source} got {got}")
        await people.answer(PHONES_PER_ADDRESS)  # or Asterisk closes them after 32 seconds
    got = await people.join(PEOPLE[-1], 1)
    need(got == {429: 1}, f"one phone more than {PHONES} got {got}")
    need(" connections:REJECTED " in logs("proxy"), "the log does not say which limit it was")

    # Together with the phones, these are more connections than nginx can have.
    # It has to give up theirs, and not those of the phones.
    async def stranger():
        return await people.open(PEOPLE[-1])
    strangers = await asyncio.gather(*(stranger() for _ in range(600)), return_exceptions=True)
    await people.answer()
    used = [memory("proxy"), memory("relay"), memory("asterisk")]
    for link in strangers:
        if isinstance(link, tuple):
            link[1].transport.abort()
    return f"{len(people.phones)} phones. " + ", ".join(used)


def memory(service):
    """The most that a service has used, which must leave a quarter of its limit."""
    text = compose("exec", "-T", service, "sh", "-c",
                   "cd /sys/fs/cgroup && cat memory.peak memory.max && grep '^oom_kill ' memory.events")
    peak, limit, _, killed = text.split()
    text = f"{service} used {int(peak) >> 20} of {int(limit) >> 20} MB"
    need(killed == "0", f"{text}, and lost a process to that")
    need(int(peak) <= int(limit) * 0.75, text)
    return text


def limit_of_pages():
    """Requests that never end. Each takes a place until the proxy gives up on it."""
    links = [tls(source=PEOPLE[-3]) for _ in range(PAGES_PER_ADDRESS + 8)]
    got = collections.Counter()
    for link in links:
        link.sendall(f"POST /api/v1/pair HTTP/1.1\r\nHost: {NAME}\r\nContent-Length: 9\r\n\r\n".encode())
    time.sleep(1)
    for link in links:
        link.settimeout(0.1)
        try:
            got[link.recv(4096).split(b"\r\n")[0].decode()] += 1
        except TimeoutError:
            got["waiting"] += 1
    status = ask("GET", "/healthz", source=PEOPLE[0])[0]
    for link in links:
        link.close()
    need(got == {"waiting": PAGES_PER_ADDRESS, "HTTP/1.1 429 Too Many Requests": 8}, f"one address got {dict(got)}")
    need(status == 200, f"meanwhile another address got {status}")


# --- Calls ---


class Desk(softphone.Softphone):
    """In the office, where the app is not. A phone that is on both networks could
    change its address when the call moves, and Asterisk then ignores its sound."""

    def __init__(self, work, **options):
        with inside("office"):
            super().__init__("desk", work, OFFICE, B, site["102"]["username"], site["102"]["password"], **options)

    def launch(self):
        with inside("office"):
            super().launch()


class App(softphone.MobilePhone):
    """Changes to a new connection during a call, as the app must.

    baresip has one connection, to this relay, and does not notice. The relay has
    one to the proxy, and move() opens the next.
    """

    def __init__(self, work, **options):
        super().__init__("app", work, PUBLIC, A, site["mobile"]["username"], site["mobile"]["password"], **options)
        self._websocket = ("127.0.0.1", 8088)  # what Asterisk now writes in Contact
        self._phone = self._up = None
        self.link = 0  # which connection is in use: 1, 2, ...
        self.lost = threading.Event()  # that connection has ended
        self.got = []  # "connection: first line (CSeq)" of all that came
        self.call_ids = []  # from X-PBX-Call-ID

    def _accept(self):
        try:
            self._phone, _ = self._relay.accept()
            self._links.append(self._phone)
            greeting = next(self._fix_path(self._phone))
            # nginx looks at this as well as at the name in TLS.
            self._hello = re.sub(rb"(?i)\r\nHost:[^\r]*", b"\r\nHost: " + NAME.encode(), greeting, count=1)
            self._phone.sendall(self.move())
            while data := self._phone.recv(65536):
                try:
                    self._up.sendall(data)
                except OSError:
                    pass  # between two connections
        except (OSError, EOFError, AssertionError) as error:
            self.got.append(f"{self.link}: the relay stopped: {error!r}")
        if self._up:
            self._shut(self._up)

    @staticmethod
    def _shut(link):
        try:
            link.shutdown(socket.SHUT_RDWR)
        except OSError:
            pass

    def move(self):
        """Open a new connection and use it from now on. Returns the proxy's answer."""
        up = socket.create_connection(TLS_CLIENT, 5)
        try:
            up.sendall(self._hello)
            chunks, head = self._fix_contacts(up), b""
            while not head.endswith(b"\r\n\r\n"):
                head += next(chunks)
            need(b" 101 " in head.split(b"\r\n")[0], f"no WebSocket: {head[:40]}")
        except Exception as error:
            self._shut(up)
            up.close()
            raise AssertionError(f"no new connection through the proxy: {error!r}") from None
        up.settimeout(None)
        self._links.append(up)
        self.lost.clear()
        self._up, self.link = up, self.link + 1
        threading.Thread(target=self._down, args=(chunks, self.link), daemon=True).start()
        return head

    def _down(self, chunks, link):
        try:
            for data in chunks:
                text = data[4 if data[1] == 126 else 2:]
                if cseq := re.search(rb"(?i)\nCSeq: *([^\r]+)", text):
                    self.got.append(f"{link}: {text.split(bytes([13]))[0].decode()} ({cseq[1].decode()})")
                if call := re.search(rb"(?i)\nX-PBX-Call-ID: *([^\r]+)", text):
                    self.call_ids.append(secret(call[1].decode()))
                self._phone.sendall(data)
        except (OSError, EOFError):
            pass
        if link == self.link:
            self.lost.set()

    def need_message(self, pattern, why):
        need(any(re.match(pattern, line) for line in self.got), why)


@contextlib.contextmanager
def phones(**options):
    """Both of them, signed in. If something goes wrong, their logs are shown."""
    work = tempfile.mkdtemp(prefix="call-")
    with Desk(work) as desk, App(work, **options) as app:
        try:
            desk.wait_registered()
            app.wait_registered()
            yield desk, app
        except Exception:
            print("      SIP that reached the app, by connection:", *app.got[-25:], sep="\n        ")
            for phone in (desk, app):
                print(f"      From the log of {phone.name}:",
                      run("sh", "-c", LOG_LINES, "sh", f"{phone.dir}/baresip.log"), sep="\n")
            raise


def calls_move(count=3):
    """More than one, because ICE does not take the same path every time."""
    shares = []
    for number in range(1, count + 1):
        try:
            with phones() as (desk, app):
                shares.append(call_moves(desk, app, server_too=number == 1))
        except (AssertionError, softphone.PhoneError) as error:
            raise AssertionError(f"call {number} of {count}: {error}") from None
    return "sound around the restarts, at the desk and in the app: " + ", ".join(shares)


def call_moves(desk, app, server_too):
    """The proxy restarts in a call. In one of the calls the server does so first."""
    softphone.connect(app, desk, "102")
    began = time.monotonic()
    softphone.talk(2, app, desk)

    if server_too:
        before = container("server", ".State.StartedAt")
        compose("restart", "server")
        need(container("server", ".State.StartedAt") != before, "the server did not restart")
        until(60, connected)
        softphone.talk(1, app, desk)

    compose("restart", "proxy")
    need(app.lost.wait(5), "the old connection outlived the proxy, so nothing had to move")
    softphone.talk(3, app, desk)

    # What the app will do: connect, register, and send the call's offer again.
    # baresip has no command to register again, but takes the account twice.
    until(30, app.move)
    since = app.mark()
    app.sign_in()
    answer = app.wait("REGISTER_OK", "REGISTER_FAIL", since=since)
    need(answer["type"] == "REGISTER_OK", f"registering again was refused: {answer.get('param')}")
    moved = time.monotonic()
    app.command("reinvite")
    until(5, lambda: app.need_message(r"2: SIP/2\.0 200 .*\(\d+ INVITE\)",
                                      "Asterisk did not accept the new offer on the new connection"), 0.1)
    after = softphone.talk(3, app, desk)

    # The desk hangs up, so the app can hear of it only on the new connection.
    ended = time.monotonic()
    sides = softphone.end_call(desk, app, (B, A), after)
    app.need_message(r"2: BYE ", "the end of the call did not come on the new connection")
    need(all(side.ok for side in sides), "after the move: " + "; ".join(map(str, sides)))
    # Sound never passes the proxy, so nobody may notice its restart.
    shares = []
    for phone, tone in ((desk, A), (app, B)):
        heard = audio.measure(phone.wav, last=moved - began, until=ended - moved)
        shares.append(heard.seconds[tone] / (moved - began))
        need(shares[-1] >= 0.9, f"{phone.name} heard the other for only {shares[-1]:.0%} of the {moved - began:.1f} s "
                                f"around the restart, in a recording of {heard.recorded:.1f} s")
    return f"{shares[0]:.0%} {shares[1]:.0%}"


def call_state():
    """The app asks about a call by its ID, which is then in the address of a page."""
    with phones(manual=True) as (desk, app):
        desk.dial("101")
        app.wait("CALL_INCOMING")
        need(app.call_ids, "the call has no ID")

        def is_now(state):
            now = api("GET", f"/api/v1/device/calls/{app.call_ids[-1]}", token=site["token"])["state"]
            need(now == state, f"the call is {now}, not {state}")
        until(5, lambda: is_now("ringing"))
        desk.hangup()
        until(5, lambda: is_now("ended"))


# --- Logs ---


def raw(data):
    """Send something that is not a good request. Returns the status."""
    with tls() as link:
        link.sendall(data)
        return int(link.recv(4096).split()[1])


def leave_traces():
    """Put something recognisable wherever a client can put something.

    Returns what the proxy's log must have about it: kind and status.
    """
    def mark(where):
        return secret(f"{where}-{secrets.token_hex(8)}")

    everywhere = {name: mark(name) for name in ("Referer", "User-Agent", "Cookie", "X-Forwarded-For", "Origin", "X-Any")}
    bearer = {"Authorization": f"Bearer {mark('bearer')}"}
    traces = []

    def trace(kind, wanted, status):
        need(status in (wanted if isinstance(wanted, tuple) else (wanted,)), f"{kind}: {status}, not {wanted}")
        traces.append((kind, status))

    trace("page", 200, ask("GET", f"/extensions/101?{mark('query')}", headers=everywhere)[0])
    trace("page", 404, ask("GET", f"/{mark('page')}", headers=everywhere)[0])
    trace("api", 401, ask("GET", f"/api/v1/device/calls/{mark('call')}", headers=everywhere | bearer)[0])
    trace("api", 403, ask("POST", "/api/v1/pair", {"code": mark("code"), "device_name": "x", "platform": "ios"})[0])
    sign_in = {"name": mark("name"), "password": mark("password"), "totp": "000000"}
    status = ask("POST", "/api/v1/session", sign_in, {"Origin": f"https://{NAME}"})[0]
    need(400 <= status < 500, f"signing in with a wrong password got {status}")
    trace("api", 413, ask("POST", f"/api/v1/{mark('big')}", "x" * 20000)[0])
    trace("page", 421, ask("GET", f"/{mark('page')}", headers={"Host": f"{mark('host')}.test"})[0])
    trace("page", 414, raw(f"GET /{mark('long') * 1500} HTTP/1.1\r\nHost: {NAME}\r\n\r\n".encode()))
    trace("page", 400, raw(f"{mark('nonsense')}\r\n\r\n".encode()))
    more = "".join(f"{name}: {value}\r\n" for name, value in everywhere.items())
    trace("ws", 101, raw(hello(path=f"/ws?{mark('query')}", more=more)))
    trace("ws", 400, raw(hello("chat", path=f"/ws?{mark('query')}", more=more)))
    with contextlib.suppress(ssl.SSLError):
        tls(f"{mark('name')}.test").close()

    # nginx says most about a request when it cannot pass it on.
    compose("stop", "server", "relay")
    try:
        trace("api", (502, 504), ask("GET", f"/api/v1/device/calls/{mark('call')}", headers=everywhere | bearer)[0])
        trace("ws", 502, raw(hello(path=f"/ws?{mark('query')}", more=more)))
    finally:
        compose("start", "server", "relay")
    until(60, connected)
    return traces


def logs(service):
    """The files themselves, with those that were started before the current one."""
    name = container(service, ".LogPath")
    text = ""
    for path in sorted(glob.glob(f"{name}*"), reverse=True):
        with open(path) as f:
            text += "".join(json.loads(line)["log"] for line in f)
    need(text, f"the log of {service} is empty, so this shows nothing")
    return text


def nothing_private_in_logs():
    traces = leave_traces()
    lines = logs("proxy").splitlines()
    # Nothing but these fields, and what nginx says about itself.
    request = re.compile(r"\S+T\S+ (?P<who>\S+) (?P<kind>page|ws|api) (?P<status>\d{3}) [\d.]+s "
                         r"connections:(-|PASSED|REJECTED) rate:(-|PASSED|REJECTED)")
    seen = collections.Counter()
    for line in lines:
        if found := request.fullmatch(line):
            ipaddress.ip_address(found["who"])
            seen[found["kind"], int(found["status"])] += 1
        else:
            need(re.match(r"\d{4}/\d\d/\d\d [\d:]+ \[\w+\] |nginx: |entrypoint: ", line) and "request:" not in line
                 and "client:" not in line, f"an unexpected line in the log of the proxy: {line[:200]}")
    for trace in traces:
        need(seen[trace], f"the log has no line for {trace}, so this shows nothing: {dict(seen)}")

    secrets_seen = set(site["secret"])
    for service in ("proxy", "relay", "server", "asterisk"):
        text = logs(service)
        for value in secrets_seen:
            need(value not in text, f"the log of {service} has {value[:12]}...")
    return f"{len(secrets_seen)} secrets, {sum(seen.values())} requests"


# --- What runs when ---


def works(when, firewall):
    check(f"{when}: relay through Unix sockets", relay)
    check(f"{when}: every service is confined", confined)
    check(f"{when}: ports closed", closed)
    check(f"{when}: SIP only from private addresses", lambda: sip_only_private(firewall))
    check(f"{when}: client addresses, IPv4 and IPv6", client_address)
    check(f"{when}: a call moves to a new WebSocket", calls_move)


def main(stage, weekly):
    if stage == "no firewall":
        check("every service is hardened in the compose file", hardened)
        check("every outside image has a digest", outside_images)
        check("certificate over 443", certificate)
        check("other names refused", other_names)
        check("an administrator and a mobile phone set up", set_up)
        check("the app asks about a call", call_state)
    else:
        with open(STATE) as f:
            site.update(json.load(f))
        until(30, authority)
    works(stage, firewall=stage != "no firewall")
    if stage == "no firewall":
        check("relay back after a crash", relay_killed)
        check("phones per address, IPv4 and IPv6", lambda: crowd(limit_per_address))
        check("requests per address", limit_of_pages)
        check(f"{PHONES} phones", lambda: crowd(full_house))
        # Before the next one, because Docker drops the log with the container.
        check("nothing private in any log", nothing_private_in_logs)
        check("own certificate", own_certificate)
        if weekly:
            check("renewal with a WebSocket open", renewal)
    if stage == "after a power cut":
        check("still nothing private in any log", nothing_private_in_logs)
    with open(STATE, "w") as f:
        json.dump(site, f)
    if failed:
        print(f"--- Logs, after {len(failed)} failed", flush=True)
        print(compose("ps", "-a"), compose("logs", "--no-color", "--tail", "25"),
              run("sh", "-c", "tail -n 12 /var/log/authority.log /var/log/names.log /var/log/socat.log"), flush=True)
    return bool(failed)


if __name__ == "__main__":
    # 800 phones and the strangers.
    most = resource.getrlimit(resource.RLIMIT_NOFILE)[1]
    resource.setrlimit(resource.RLIMIT_NOFILE, (most, most))
    sys.exit(main(sys.argv[1], "--weekly" in sys.argv))
