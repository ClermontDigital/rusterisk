# Backlog

Smaller work that the reviews found and that has not been done yet. A fault that
could stop calls, block an emergency call or let someone in is fixed before the
code is merged, and is not kept here.

## Before running at a site

Rusterisk is not ready for production. A test site also needs these:

- **Another phone for emergencies.** There is no trunk yet, so every emergency
  call is refused at once with 503.
- **A firewall.** UDP 5060 listens on every address, and must not be reachable
  from the internet.
- **All three addresses set** when Asterisk uses the host's network: `AMI_BIND`,
  `WS_BIND` and `WS_PERMIT`.
- **An image built from this source.** The build runs the tests for the dialplan
  and the start script.

## Phone engine

- Refuse `AMI_BIND` on a bridge that has a physical port (`brif/*/device`). An
  office network on such a bridge is accepted today. AMI still needs its secret.
- Refuse public networks in `WS_PERMIT`.
- Raise an alert when AMI or port 8088 falls back to 127.0.0.1, and when disk
  space is low.
- Keep emergency attempts for longer. Many attempts can push old ones out of
  `Emergency.csv`, and only one old file is kept. A full disk, or a stop in the
  middle of a rotation, leaves them in `Master.csv.1` to `.9` only.
- Without a route to the internet in the first 14 seconds, phones outside the site
  have no audio until Asterisk restarts. Try again later instead.
- If `asterisk-control` does not resolve at startup, AMI and mobile phones stay
  down until a restart. Try again later instead.
- Raise an alert when Asterisk hangs, or when call records cannot be saved.
- Test the limit on call legs.
- Make the dialplan check follow `Goto` and `Gosub`, before trunks are added.
- Clear Referred-By in `[emergency-call]` when trunks are added.
- Decide which outside-line prefixes also reach emergency numbers, such as 9-911,
  when trunks are added. The dialplan, the server and the app must agree.
- Remove `app_playback` and `func_callerid`. The test trunk in
  `tests/test-trunk.conf` uses the second one, so change that first. Review the modules that wait for
  voicemail.

## Production setup

- Write a compose file for production, with fixed subnets for the bridges.
- Add the TLS proxy. It must pass only `/ws` with the subprotocol `sip`, and limit
  connections from each address.
- Rebuild the images on a schedule with `--pull --no-cache`, and watch for
  security advisories from Asterisk and pjproject.

## Waking mobile phones

- Give the AMI client one reader that passes events on. It drops events that
  arrive while it waits for an answer, so wake-ups would be lost.

## Server

Before phones connect from outside the site:

- Give phones their own request slots, limit connections from each address, and
  limit how often one phone can change its push target. Phones and the admin share
  64 slots today, so one paired phone with slow requests could delay its removal.
- Check the limit on wrong pairing codes again after the wait for a slot, and do
  not hold a slot while a request is still arriving.
- Say in the setup guide that the proxy must overwrite or append to
  `X-Forwarded-For`, that `RUSTERISK_TRUSTED_PROXIES` names the proxy and not its
  whole network, and that the API needs TLS beyond this machine.

Other work:

- Let one row that is not valid UTF-8 be left out like other bad rows. It stops
  every later change today.
- Document backups. A copy made during a change may be unusable, copies hold
  secrets, and restoring one brings back phones removed since it was made. Copy
  the database before a migration too.
- Never edit a migration once a test site has run it. Add a new one.
- Check the generated files on a timer. Files lost while AMI stays connected are
  noticed only at the next change or reconnection.
- Let the API list and delete an extension whose stored number is invalid, and
  warn when an existing extension has become an emergency number.
- Warn when requests come through a proxy that is not in
  `RUSTERISK_TRUSTED_PROXIES`, because all phones then share one limit.
- Ignore `RUSTERISK_START_EMPTY` after it has been used once. Left on, it hides a
  later loss of the database.
- Document that pairing codes expire by the wall clock.
- Correct the comment in `db.rs` about moving to another database: opening it and
  the limit of 10 devices would change as well.
- Test a connection lost during a reload, and the 503 when a change takes too long.
- Document how to replace the admin token.
- Add an API route for the audit record, and copy it to a second place. Record
  changes of push target, and starts with `RUSTERISK_START_EMPTY`.
- Move to an SQLite library without RUSTSEC-2026-0459 before the first release.
  This needs Rust 1.94 or newer.
