"""Stop before starting anything if this run could touch something else.

Reads `docker compose config --format json` on standard input. Everything the
run creates must belong to its own project, and nothing may be published on
the host, so a developer's running setup is left alone. The only files that may
come from the host are those that this run wrote.
"""

import json
import sys


WRITTEN = ("extensions.conf", "manager.conf", "apple.p8")


def problems(config, project):
    written = tuple(f"/tests/output/{project}/{name}" for name in WRITTEN)
    for name, service in config["services"].items():
        if "container_name" in service:
            yield f"service {name} has a fixed container name"
        if service.get("ports"):
            yield f"service {name} publishes a port on the host: {service['ports']}"
        if service.get("network_mode"):
            yield f"service {name} uses network mode {service['network_mode']}"
        if not service.get("image", "").startswith("rusterisk-test-"):
            yield f"service {name} does not use a test image name"
        for mount in service.get("volumes", []):
            ours = mount.get("source", "").endswith(written) and mount.get("read_only")
            if mount["type"] == "bind" and not ours:
                yield f"service {name} mounts {mount['source']} from the host"
    for kind in ("volumes", "networks"):
        for name, item in (config.get(kind) or {}).items():
            if item.get("external") or not item["name"].startswith(project + "_"):
                yield f"{kind[:-1]} {name} is shared with other projects"


if __name__ == "__main__":
    found = list(problems(json.load(sys.stdin), sys.argv[1]))
    for problem in found:
        print(f"not isolated: {problem}", file=sys.stderr)
    sys.exit(1 if found else 0)
