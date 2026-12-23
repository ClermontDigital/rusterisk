# Asterisk image

Asterisk 22 with a fixed set of modules and a fixed configuration. The server
supplies only data, in the `generated` volume. The design is in
[docs/ARCHITECTURE.md](../docs/ARCHITECTURE.md), and every setting is described
at the top of [docker-entrypoint.sh](docker-entrypoint.sh).

| Path | Contents |
|---|---|
| `build/modules.list` | Every module in the image. Changing it compiles Asterisk again |
| `config/` | The configuration. Changing it does not compile anything |
| `docker-entrypoint.sh` | Writes the settings that depend on the site, then starts Asterisk |
| `check-dialplan.sh` | Stops the build if calls, transfers or forwards could reach more than they should |
| `tests/` | Tests for those two scripts. Every build runs them |
| `testdata/` | Sample generated files, for running the image without the server |

## Upgrade without cutting off calls

`docker compose up -d` replaces the container at once and ends every call. To let
calls finish first:

```sh
docker compose build asterisk
pbx=$(docker compose ps -q asterisk)

# Do not start the old version again when it stops.
docker update --restart no "$pbx"

# Stop once no calls are left, which this command waits for. New calls still
# work, so nobody is refused an emergency call while you wait.
docker compose exec asterisk asterisk -rx 'core stop when convenient'
docker wait "$pbx"

docker compose up -d --force-recreate asterisk
```

`--force-recreate` matters: if the image did not change, Docker would otherwise
keep the old container, which no longer starts by itself after a reboot.
No calls are possible for a few seconds during the last step. Desk phones do not
have to register again. Mobile phones have to reconnect.

To give up waiting, run these in another terminal:

```sh
docker compose exec asterisk asterisk -rx 'core abort shutdown'
docker update --restart unless-stopped "$(docker compose ps -q asterisk)"
```

## Security updates

Versions are pinned, so nothing changes until you rebuild. Rebuild on a schedule,
such as weekly, and then upgrade as above:

```sh
docker compose build --pull --no-cache asterisk
```

`--no-cache` matters: without it, Docker reuses the old layer and installs no
Debian updates. It also compiles Asterisk again, which takes a few minutes.

These need an edit in the `Dockerfile`, so watch for their announcements:

| What | Where |
|---|---|
| Asterisk | `ASTERISK_VERSION` and `ASTERISK_SHA256` |
| pjproject, the SIP library | `PJPROJECT_COMMIT` |
| The Debian base image | `DEBIAN`. Rebuilding already updates the packages inside it |

## Call records

They are in `log/cdr-csv` on the `asterisk-spool` volume. `Master.csv` is the
newest. A new file starts every 10 MB, and nine old ones are kept.
`Emergency.csv` holds every attempt to call an emergency number that has been
moved out of `Master.csv`, and goes back much further.

## When the public address changes

`RUSTERISK_EXTERNAL_ADDRESS` is looked up only when the container starts. If the
address behind the name changes, restart Asterisk, or phones outside the site
will have no audio.
