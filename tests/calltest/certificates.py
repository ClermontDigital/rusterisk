"""Makes the certificates of the fronts, and puts them where a person would put them.

    python3 -m calltest.certificates web=pbx.example phones=phones.example

Runs as root in a container of its own, before anything else starts. No other container gets the key
of the authority, and the tests get its certificate, so that they can check a front as a browser does.
"""

import os
import subprocess
import sys

AUTHORITY = "/work/authority.pem"
# As the program that will order them. A front only has the group.
OWNER = 10005
GROUPS = {"web": 10003, "phones": 10004}
# Old phones know nothing but RSA. No test here is one of them, so the key is not as long as that of
# an office has to be, and the authority above it has none of RSA.
KEYS = {"web": ["ec", "-pkeyopt", "ec_paramgen_curve:P-256"], "phones": ["rsa:2048"]}


def make(name, key, certificate, kind, *more):
    """Without a file of settings, or it would add some of its own."""
    made = subprocess.run(["openssl", "req", "-x509", "-config", "/dev/stdin", "-nodes",
                           "-days", "90", "-subj", f"/CN={name}", "-newkey", *kind,
                           "-keyout", key, "-out", certificate,
                           "-addext", "subjectKeyIdentifier=hash",
                           "-addext", "authorityKeyIdentifier=keyid", *more],
                          input="[req]\ndistinguished_name=name\n[name]\n", text=True,
                          capture_output=True)
    if made.returncode:
        sys.exit(f"openssl made no certificate for {name}. It says:\n{made.stderr}")


def main(scratch="/tmp", folder="/tls", authority=AUTHORITY):
    secret = f"{scratch}/authority.key"
    make("The authority of these tests", secret, authority, KEYS["web"],
         "-addext", "basicConstraints=critical,CA:TRUE",
         "-addext", "keyUsage=critical,keyCertSign,cRLSign")
    for each in sys.argv[1:]:
        role, name = each.split("=")
        key, certificate = f"{scratch}/{role}.key", f"{scratch}/{role}.crt"
        make(name, key, certificate, KEYS[role], "-CA", authority, "-CAkey", secret,
             "-addext", f"subjectAltName=DNS:{name}",
             "-addext", "basicConstraints=critical,CA:FALSE",
             "-addext", "keyUsage=critical,digitalSignature",
             "-addext", "extendedKeyUsage=serverAuth")
        files = {"current.pem": [key, certificate]}
        if role == "phones":  # it shows only what leads to one of these
            files["roots.pem"] = [authority]
        for file, parts in files.items():
            path = f"{folder}/{role}/{file}"
            with open(path, "w", opener=lambda *args: os.open(*args, mode=0o640)) as f:
                for part in parts:
                    with open(part) as text:
                        f.write(text.read())
            os.chown(path, OWNER, GROUPS[role])
        os.chown(f"{folder}/{role}", OWNER, GROUPS[role])
        os.chmod(f"{folder}/{role}", 0o2750)


if __name__ == "__main__":
    main()
